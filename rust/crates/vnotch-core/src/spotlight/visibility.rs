//! Filesystem visibility rules, UNC path filtering, and query builders for Spotlight.

use std::fmt::Write as _;

/// Directories excluded from unsolicited filesystem discovery and Everything queries.
pub const HIDDEN_DIRECTORIES: &[&str] = &[
    "AppData",
    "$Recycle.Bin",
    "System Volume Information",
    ".git",
    ".svn",
    ".hg",
    ".vs",
    ".vscode",
    ".idea",
    ".cache",
    ".nuget",
    "node_modules",
    "__pycache__",
    "obj",
    "Cache",
    "Caches",
    "Temp",
];

/// File extensions excluded from unsolicited filesystem discovery unless queried by exact filename.
pub const HIDDEN_EXTENSIONS: &[&str] = &[
    ".dll",
    ".sys",
    ".drv",
    ".ocx",
    ".pdb",
    ".obj",
    ".lib",
    ".exp",
    ".ilk",
    ".iobj",
    ".ipdb",
    ".pch",
    ".tlog",
    ".dmp",
    ".mui",
    ".cat",
    ".tmp",
    ".temp",
    ".cache",
    ".etl",
    ".manifest",
];

/// Trims surrounding Unicode whitespace and double quotes from a Spotlight query.
#[must_use]
pub fn trim_quotes(query: &str) -> &str {
    query.trim().trim_matches('"')
}

/// Returns `true` when `path` is a rooted drive path (`C:\...`) or UNC prefix (`\\...`).
#[must_use]
pub fn is_path_fully_qualified(path: &str) -> bool {
    let bytes = path.as_bytes();
    if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/')
    {
        return true;
    }
    bytes.len() >= 2 && matches!(bytes[0], b'\\' | b'/') && matches!(bytes[1], b'\\' | b'/')
}

/// Returns `true` when `query` specifies an explicit rooted filesystem path.
#[must_use]
pub fn is_explicit_path(query: &str) -> bool {
    is_path_fully_qualified(trim_quotes(query))
}

/// Returns `true` when `query` is long enough (`>= 2` trimmed chars) or an explicit path.
#[must_use]
pub fn should_search(query: &str) -> bool {
    query.trim().chars().count() >= 2 || is_explicit_path(query)
}

/// Returns `true` when `query` looks like a bare `name.ext` filename without path separators or wildcards.
#[must_use]
pub fn is_file_name_query(query: &str) -> bool {
    let name = trim_quotes(query);
    if name.chars().count() <= 2 {
        return false;
    }
    if name
        .chars()
        .any(|c| matches!(c, '\\' | '/' | '*' | '?' | ':' | '<' | '>' | '|'))
    {
        return false;
    }
    !get_stem(name).is_empty() && get_extension(name).chars().count() > 1
}

/// Returns `true` when `path` targets a UNC share (`\\server\share`, `file://server/...`, `\\?\UNC\...`).
#[must_use]
pub fn is_unc_path(path: &str) -> bool {
    let s = path.trim();
    if s.len() < 2 {
        return false;
    }
    if let Some(rest) = strip_file_scheme(s) {
        if rest.is_empty() || matches!(rest.as_bytes()[0], b'/' | b'\\') {
            return false;
        }
        if starts_with_ascii_icase(rest, "localhost/")
            || starts_with_ascii_icase(rest, "localhost\\")
        {
            return false;
        }
        let rb = rest.as_bytes();
        if rb.len() >= 2 && rb[0].is_ascii_alphabetic() && matches!(rb[1], b':' | b'|') {
            return false;
        }
        return true;
    }
    let bytes = s.as_bytes();
    let starts_back = bytes[0] == b'\\' && bytes[1] == b'\\';
    let starts_forward = bytes[0] == b'/' && bytes[1] == b'/';
    if !starts_back && !starts_forward {
        return false;
    }
    if bytes.len() >= 4 && starts_back && matches!(bytes[2], b'?' | b'.') && bytes[3] == b'\\' {
        let rest = &s[4..];
        return starts_with_ascii_icase(rest, "UNC\\") || starts_with_ascii_icase(rest, "UNC/");
    }
    true
}

/// Item and root classification flags for [`should_include`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct VisibilityFlags {
    /// True when the item represents a directory.
    pub is_folder: bool,
    /// True when the item resides under an OS hidden root directory.
    pub is_under_hidden_root: bool,
}

/// Evaluates whether a filesystem item at `target` should be shown for `query`.
#[must_use]
pub fn should_include(target: &str, query: &str, flags: VisibilityFlags) -> bool {
    if is_unc_path(target) {
        return false;
    }
    let norm_path = normalize_slashes(target);
    if is_explicit_path(query) {
        let norm_q = normalize_slashes(trim_quotes(query));
        return starts_with_icase(&norm_path, &norm_q);
    }
    if is_file_name_query(query) && equals_icase(get_file_name(&norm_path), trim_quotes(query)) {
        return true;
    }
    if flags.is_under_hidden_root || has_hidden_segment(&norm_path) {
        return false;
    }
    if flags.is_folder {
        return true;
    }
    let ext = get_extension(&norm_path);
    !HIDDEN_EXTENSIONS
        .iter()
        .any(|&h| ext.eq_ignore_ascii_case(h))
}

/// Evaluates whether `target` falls under any of `hidden_roots` (case-insensitive boundary check).
#[must_use]
pub fn is_under_any_hidden_root(target: &str, hidden_roots: &[String]) -> bool {
    let norm = normalize_slashes(target);
    hidden_roots.iter().any(|root| {
        let trimmed = root.trim_end_matches(['\\', '/']);
        equals_icase(&norm, trimmed)
            || (norm.len() > trimmed.len()
                && starts_with_icase(&norm, trimmed)
                && norm.as_bytes().get(trimmed.len()) == Some(&b'\\'))
    })
}

fn sanitize_everything_query_terms(query: &str) -> String {
    let replaced = query.replace(['<', '>', '|'], " ");
    let mut out = String::with_capacity(replaced.len());
    for term in replaced.split_whitespace() {
        let stripped = term.trim_start_matches('!');
        if stripped.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(stripped);
    }
    out
}

/// Builds the Everything IPC query string with hidden root/directory/extension exclusions.
#[must_use]
pub fn build_everything_query(query: &str, hidden_roots: &[String]) -> String {
    if is_explicit_path(query) || is_file_name_query(query) {
        return query.to_owned();
    }
    let sanitized = sanitize_everything_query_terms(query);
    let mut out = String::with_capacity(sanitized.len() + 512);
    out.push('<');
    out.push_str(&sanitized);
    out.push('>');
    for root in hidden_roots {
        let trimmed = root.trim_end_matches(['\\', '/']);
        if !trimmed.is_empty() {
            let _ = write!(out, " !\"{trimmed}\\\"");
        }
    }
    for dir in HIDDEN_DIRECTORIES {
        let _ = write!(out, " !\"\\{dir}\\\"");
    }
    for ext in HIDDEN_EXTENSIONS {
        let _ = write!(out, " !*{ext}");
    }
    out
}

/// Builds the Windows Search SQL `AND NOT SCOPE=...` exclusion suffix.
#[must_use]
pub fn build_windows_scope(query: &str, hidden_roots: &[String]) -> String {
    if is_explicit_path(query) || is_file_name_query(query) {
        return String::new();
    }
    let mut out = String::with_capacity(256);
    for root in hidden_roots {
        let trimmed = root.trim_end_matches(['\\', '/']);
        if trimmed.is_empty() {
            continue;
        }
        out.push_str(" AND NOT SCOPE='file:");
        for ch in trimmed.chars() {
            match ch {
                '\\' => out.push('/'),
                '\'' => out.push_str("''"),
                _ => out.push(ch),
            }
        }
        out.push_str("/'");
    }
    out
}

/// Extracts the filename component splitting on `\`, `/`, and `:`.
#[must_use]
pub fn get_file_name(path: &str) -> &str {
    match path.rfind(['\\', '/', ':']) {
        Some(idx) => &path[idx + 1..],
        None => path,
    }
}

/// Extracts the extension (including `.`) when not trailing at the end of `path`.
#[must_use]
pub fn get_extension(path: &str) -> &str {
    let name = get_file_name(path);
    match name.rfind('.') {
        Some(idx) if idx + 1 < name.len() => &name[idx..],
        _ => "",
    }
}

/// Extracts the filename stem up to the final `.`.
#[must_use]
pub fn get_stem(path: &str) -> &str {
    let name = get_file_name(path);
    match name.rfind('.') {
        Some(idx) => &name[..idx],
        None => name,
    }
}

pub(crate) fn normalize_slashes(path: &str) -> String {
    if path.contains('/') {
        path.replace('/', "\\")
    } else {
        path.to_owned()
    }
}

pub(crate) fn equals_icase(lhs: &str, rhs: &str) -> bool {
    if lhs.is_ascii() && rhs.is_ascii() {
        return lhs.eq_ignore_ascii_case(rhs);
    }
    let mut l_chars = lhs.chars().flat_map(char::to_lowercase);
    let mut r_chars = rhs.chars().flat_map(char::to_lowercase);
    l_chars.by_ref().eq(r_chars.by_ref())
}

pub(crate) fn starts_with_icase(haystack: &str, prefix: &str) -> bool {
    if haystack.is_ascii() && prefix.is_ascii() {
        return haystack.len() >= prefix.len()
            && haystack.as_bytes()[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes());
    }
    let mut h_chars = haystack.chars().flat_map(char::to_lowercase);
    for p in prefix.chars().flat_map(char::to_lowercase) {
        if h_chars.next() != Some(p) {
            return false;
        }
    }
    true
}

fn starts_with_ascii_icase(haystack: &str, prefix: &str) -> bool {
    haystack.len() >= prefix.len()
        && haystack.as_bytes()[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes())
}

fn strip_file_scheme(s: &str) -> Option<&str> {
    if starts_with_ascii_icase(s, "file://") || starts_with_ascii_icase(s, "file\\\\") {
        Some(&s[7..])
    } else {
        None
    }
}

fn has_hidden_segment(norm_path: &str) -> bool {
    norm_path
        .split('\\')
        .filter(|seg| !seg.is_empty())
        .any(|seg| HIDDEN_DIRECTORIES.iter().any(|&dir| equals_icase(seg, dir)))
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn generated_build_artifacts_require_an_explicit_filename_or_path() {
        let flags = VisibilityFlags::default();
        for name in [
            "budget.lib",
            "budget.exp",
            "budget.ilk",
            "budget.ipdb",
            "budget.pch",
        ] {
            let target = format!(r"C:\Work\{name}");
            assert!(!should_include(&target, "budget", flags));
            assert!(should_include(&target, name, flags));
            assert!(should_include(&target, &target, flags));
        }
        assert!(should_include(r"C:\Photos\budget.png", "budget", flags));
    }

    #[test]
    fn unc_and_hidden_rules_match_expectations() {
        assert!(is_unc_path(r"\\server\share\a.txt"));
        assert!(is_unc_path("file://fileserver/share/notes.txt"));
        assert!(!is_unc_path(r"file:///C:/Users/Alice/a.txt"));
        assert!(!is_unc_path(r"C:\Tools\a.txt"));
        assert!(should_include(
            r"C:\Tools\helper.dll",
            "helper.dll",
            VisibilityFlags::default()
        ));
        assert!(!should_include(
            r"C:\Tools\helper.dll",
            "helper",
            VisibilityFlags::default()
        ));
        assert!(!should_include(
            r"C:\Custom\doc.txt",
            "doc",
            VisibilityFlags {
                is_folder: false,
                is_under_hidden_root: true
            }
        ));
    }

    #[test]
    fn everything_query_sanitizes_operators_before_exclusions() {
        let q = build_everything_query("budget> | !secret !!test<x", &[r"C:\Hidden".to_owned()]);
        assert!(q.starts_with("<budget secret test x> "));
        assert!(q.contains(r#"!"C:\Hidden\""#));
        assert!(!q[1..q.find('>').unwrap()].contains('<'));
        assert!(!q[1..q.find('>').unwrap()].contains('|'));
    }

    proptest! {
        #![proptest_config(super::super::miri_safe_proptest_config())]
        #[test]
        fn visibility_never_panics_on_arbitrary_utf8(
            target in super::super::arb_unicode_string(128),
            query in super::super::arb_unicode_string(64),
            is_folder in any::<bool>(),
            hidden in any::<bool>()
        ) {
            let _ = should_include(&target, &query, VisibilityFlags { is_folder, is_under_hidden_root: hidden });
            let _ = is_explicit_path(&query);
            let _ = is_file_name_query(&query);
            let _ = should_search(&query);
        }
    }
}
