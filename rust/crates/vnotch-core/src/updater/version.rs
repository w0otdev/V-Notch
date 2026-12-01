//! `SemVer` and 4-part .NET release version parsing and precedence comparison.

/// Parsed release version (`major.minor[.build[.revision]][-prerelease][+metadata]`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseVersion {
    /// Major version component.
    pub major: i32,
    /// Minor version component.
    pub minor: i32,
    /// Build version component (`0` when omitted).
    pub build: i32,
    /// Revision version component (`0` when omitted).
    pub revision: i32,
    /// Dot-separated prerelease identifiers (empty for stable releases).
    pub prerelease: Vec<String>,
}

/// Parsed version along with byte/UTF-16 span of the prerelease suffix inside the raw input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedReleaseVersion {
    /// Structured version numbers and prerelease identifiers.
    pub version: ReleaseVersion,
    /// Byte offset of the prerelease substring inside `raw`, if present.
    pub pre_byte_start: Option<usize>,
    /// Byte length of the prerelease substring inside `raw`.
    pub pre_byte_len: usize,
}

/// Parses `raw` release tag/version, matching `UpdateService::TryParseReleaseVersion`.
#[must_use]
pub fn try_parse_release_version(raw: &str) -> Option<ParsedReleaseVersion> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let trim_start = trimmed.as_ptr() as usize - raw.as_ptr() as usize;
    let (value, v_offset) = if let Some(rest) = trimmed.strip_prefix(['v', 'V']) {
        (rest, 1usize)
    } else {
        (trimmed, 0usize)
    };
    let (core, pre_byte_start, pre_byte_len, prerelease) =
        split_prerelease_and_meta(value, trim_start + v_offset)?;
    let (major, minor, build, revision) = parse_dotnet_version(core)?;
    Some(ParsedReleaseVersion {
        version: ReleaseVersion {
            major,
            minor,
            build,
            revision,
            prerelease,
        },
        pre_byte_start,
        pre_byte_len,
    })
}

fn split_prerelease_and_meta(
    mut value: &str,
    base_offset: usize,
) -> Option<(&str, Option<usize>, usize, Vec<String>)> {
    if let Some(plus) = value.find('+') {
        if !valid_identifiers(&value[plus + 1..], true) {
            return None;
        }
        value = &value[..plus];
    }
    let Some(dash) = value.find('-') else {
        return Some((value, None, 0, Vec::new()));
    };
    let pre = &value[dash + 1..];
    if !valid_identifiers(pre, false) {
        return None;
    }
    let pre_vec = pre.split('.').map(ToOwned::to_owned).collect();
    Some((
        &value[..dash],
        Some(base_offset + dash + 1),
        pre.len(),
        pre_vec,
    ))
}

/// Compares two version strings per `SemVer` 2.0.0 + 4-part .NET rules (`-1`, `0`, or `1`).
///
/// Returns `0` when either side fails to parse, matching `UpdateService::CompareVersions`.
#[must_use]
pub fn compare_versions(left: &str, right: &str) -> i32 {
    let (Some(a), Some(b)) = (
        try_parse_release_version(left),
        try_parse_release_version(right),
    ) else {
        return 0;
    };
    compare_parsed_versions(&a.version, &b.version)
}

/// Compares two already-parsed [`ReleaseVersion`] structs (`-1`, `0`, or `1`).
pub(crate) fn compare_parsed_versions(av: &ReleaseVersion, bv: &ReleaseVersion) -> i32 {
    for (x, y) in [
        (av.major, bv.major),
        (av.minor, bv.minor),
        (av.build, bv.build),
        (av.revision, bv.revision),
    ] {
        if x != y {
            return if x < y { -1 } else { 1 };
        }
    }
    compare_prerelease(&av.prerelease, &bv.prerelease)
}

fn compare_prerelease(a: &[String], b: &[String]) -> i32 {
    match (a.is_empty(), b.is_empty()) {
        (true, true) => return 0,
        (true, false) => return 1,
        (false, true) => return -1,
        (false, false) => {}
    }
    for (pa, pb) in a.iter().zip(b.iter()) {
        let cmp = compare_prerelease_part(pa, pb);
        if cmp != 0 {
            return cmp;
        }
    }
    match a.len().cmp(&b.len()) {
        std::cmp::Ordering::Less => -1,
        std::cmp::Ordering::Greater => 1,
        std::cmp::Ordering::Equal => 0,
    }
}

fn compare_prerelease_part(a: &str, b: &str) -> i32 {
    let a_num = !a.is_empty() && a.bytes().all(|c| c.is_ascii_digit());
    let b_num = !b.is_empty() && b.bytes().all(|c| c.is_ascii_digit());
    let ord = match (a_num, b_num) {
        (true, true) => a.len().cmp(&b.len()).then_with(|| a.cmp(b)),
        (true, false) => std::cmp::Ordering::Less,
        (false, true) => std::cmp::Ordering::Greater,
        (false, false) => a.cmp(b),
    };
    match ord {
        std::cmp::Ordering::Less => -1,
        std::cmp::Ordering::Greater => 1,
        std::cmp::Ordering::Equal => 0,
    }
}

fn valid_identifiers(value: &str, leading_zeros_allowed: bool) -> bool {
    if value.is_empty() {
        return false;
    }
    for part in value.split('.') {
        if part.is_empty() {
            return false;
        }
        let mut all_digits = true;
        for b in part.bytes() {
            if !b.is_ascii_alphanumeric() && b != b'-' {
                return false;
            }
            if !b.is_ascii_digit() {
                all_digits = false;
            }
        }
        if !leading_zeros_allowed && part.len() > 1 && part.starts_with('0') && all_digits {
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
    use super::*;

    #[test]
    fn parse_and_compare_cover_golden_edge_cases() {
        let p = try_parse_release_version(" V3.1.4.15-beta.2+build.09 ").unwrap();
        assert_eq!(
            p.version,
            ReleaseVersion {
                major: 3,
                minor: 1,
                build: 4,
                revision: 15,
                prerelease: vec!["beta".to_owned(), "2".to_owned()],
            }
        );
        assert!(try_parse_release_version("v2.4").is_some());
        for bad in ["", "1", "1.2.3.4.5", "1.2.3-01", "1.2.3-", "1.2.3+"] {
            assert!(
                try_parse_release_version(bad).is_none(),
                "expected None for {bad}"
            );
        }
        assert_eq!(compare_versions("2.0.0", "1.9.9"), 1);
        assert_eq!(compare_versions("1.0.0", "1.0.0-rc.1"), 1);
        assert_eq!(compare_versions("1.0.0-1", "1.0.0-alpha"), -1);
        assert_eq!(compare_versions("1.0.0-beta.2", "1.0.0-beta.10"), -1);
        assert_eq!(compare_versions("1.0.0-alpha", "1.0.0-alpha.1"), -1);
        assert_eq!(compare_versions("1.2.0+a", "1.2.0+b"), 0);
        assert_eq!(compare_versions("invalid", "1.0.0"), 0);
    }
}
