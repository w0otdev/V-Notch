//! Application and release version parsing, formatting, and comparison.

use std::cmp::Ordering;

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
        format!("{}.{}.{}.{}", input.major, input.minor, clamped_build, input.revision)
    } else {
        format!("{}.{}.{}", input.major, input.minor, clamped_build)
    }
}

/// Resolves the canonical application version string from assembly metadata and informational version.
#[must_use]
pub fn resolve_app_version(
    assembly: &AssemblyVersionInput,
    informational: Option<&str>,
) -> String {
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
    let mut value = raw.trim();
    if value.is_empty() {
        return None;
    }
    if value.starts_with(['v', 'V']) {
        value = &value[1..];
    }
    if let Some((head, meta)) = value.split_once('+') {
        if !valid_identifiers(meta, true) {
            return None;
        }
        value = head;
    }
    let prerelease = if let Some((head, pre)) = value.split_once('-') {
        if !valid_identifiers(pre, false) {
            return None;
        }
        value = head;
        pre.split('.').map(str::to_owned).collect()
    } else {
        Vec::new()
    };

    let (major, minor, build, revision) = parse_dotnet_version(value)?;
    Some(ParsedReleaseVersion {
        major,
        minor,
        build,
        revision,
        prerelease,
    })
}

/// Compares two release version strings (`-1`, `0`, `1`), returning `0` if either is invalid.
#[must_use]
pub fn compare_versions(left: &str, right: &str) -> i32 {
    let (Some(a), Some(b)) = (
        try_parse_release_version(left),
        try_parse_release_version(right),
    ) else {
        return 0;
    };

    let num_cmp = (a.major, a.minor, a.build, a.revision)
        .cmp(&(b.major, b.minor, b.build, b.revision));
    if num_cmp != Ordering::Equal {
        return ordering_to_i32(num_cmp);
    }
    if a.prerelease.is_empty() || b.prerelease.is_empty() {
        return match (a.prerelease.is_empty(), b.prerelease.is_empty()) {
            (true, false) => 1,
            (false, true) => -1,
            _ => 0,
        };
    }

    let len = a.prerelease.len().min(b.prerelease.len());
    for i in 0..len {
        let cmp = compare_prerelease_ident(&a.prerelease[i], &b.prerelease[i]);
        if cmp != Ordering::Equal {
            return ordering_to_i32(cmp);
        }
    }
    ordering_to_i32(a.prerelease.len().cmp(&b.prerelease.len()))
}

const fn ordering_to_i32(ord: Ordering) -> i32 {
    match ord {
        Ordering::Less => -1,
        Ordering::Equal => 0,
        Ordering::Greater => 1,
    }
}

fn compare_prerelease_ident(a: &str, b: &str) -> Ordering {
    let a_num = !a.is_empty() && a.bytes().all(|c| c.is_ascii_digit());
    let b_num = !b.is_empty() && b.bytes().all(|c| c.is_ascii_digit());
    match (a_num, b_num) {
        (true, true) => a.len().cmp(&b.len()).then_with(|| a.cmp(b)),
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
        (false, false) => a.cmp(b),
    }
}

fn valid_identifiers(value: &str, allow_numeric_leading_zeros: bool) -> bool {
    if value.is_empty() {
        return false;
    }
    for part in value.split('.') {
        if part.is_empty() {
            return false;
        }
        let mut all_digits = true;
        for b in part.bytes() {
            if !(b.is_ascii_alphanumeric() || b == b'-') {
                return false;
            }
            if !b.is_ascii_digit() {
                all_digits = false;
            }
        }
        if !allow_numeric_leading_zeros
            && part.len() > 1
            && part.starts_with('0')
            && all_digits
        {
            return false;
        }
    }
    true
}

fn parse_dotnet_version(s: &str) -> Option<(i32, i32, i32, i32)> {
    let mut parts = [0i32; 4];
    let mut count = 0usize;
    for seg in s.split('.') {
        if count >= 4 {
            return None;
        }
        parts[count] = parse_non_negative_i32(seg)?;
        count += 1;
    }
    if !(2..=4).contains(&count) {
        return None;
    }
    Some((parts[0], parts[1], parts[2], parts[3]))
}

fn parse_non_negative_i32(s: &str) -> Option<i32> {
    let trimmed = s.trim();
    if trimmed.is_empty() || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    trimmed.parse::<i32>().ok()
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
