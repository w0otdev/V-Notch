//! Outbound URL scheme allowlist validation for `SafeLauncher`.

use std::net::Ipv6Addr;

/// Classification of a candidate launch URL prefix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum UrlPrefixClass {
    /// Empty, whitespace, or disallowed `ms-settings:` page.
    Reject = 0,
    /// Exact allowlisted `ms-settings:batterysaver` URI.
    AllowedMsSettings = 1,
    /// Non-`ms-settings:` URL requiring standard scheme + syntax validation.
    CheckStandardScheme = 2,
}

/// Classifies the URL prefix before full URI parsing.
#[must_use]
pub fn classify_url_prefix(url: &str) -> UrlPrefixClass {
    if url.trim().is_empty() {
        return UrlPrefixClass::Reject;
    }
    if url.len() >= 12 && url[..12].eq_ignore_ascii_case("ms-settings:") {
        if url.eq_ignore_ascii_case("ms-settings:batterysaver") {
            return UrlPrefixClass::AllowedMsSettings;
        }
        return UrlPrefixClass::Reject;
    }
    UrlPrefixClass::CheckStandardScheme
}

/// Checks whether a parsed URI scheme (or original `ms-settings:` URI) is allowlisted.
#[must_use]
pub fn is_allowed_scheme(scheme: &str, original_string: &str) -> bool {
    if scheme.eq_ignore_ascii_case("https")
        || scheme.eq_ignore_ascii_case("http")
        || scheme.eq_ignore_ascii_case("mailto")
    {
        return true;
    }
    !original_string.is_empty() && original_string.eq_ignore_ascii_case("ms-settings:batterysaver")
}

/// Validates a raw UTF-8 URL string end-to-end without spawning a browser process.
#[must_use]
pub fn validate_url(url: &str) -> (bool, UrlPrefixClass) {
    let class = classify_url_prefix(url);
    match class {
        UrlPrefixClass::Reject => (false, class),
        UrlPrefixClass::AllowedMsSettings => (true, class),
        UrlPrefixClass::CheckStandardScheme => (is_valid_standard_url(url.trim()), class),
    }
}

fn is_valid_standard_url(url: &str) -> bool {
    if url.contains(['\0', '\r', '\n']) {
        return false;
    }
    let Some((scheme, rest)) = url.split_once(':') else {
        return false;
    };
    if scheme.eq_ignore_ascii_case("mailto") {
        return !rest.is_empty() && !rest.chars().any(char::is_whitespace);
    }
    if !(scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")) {
        return false;
    }
    let Some(after_slashes) = rest.strip_prefix("//") else {
        return false;
    };
    let authority = after_slashes
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default();
    if authority.is_empty() || authority.chars().any(char::is_whitespace) {
        return false;
    }
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, hp)| hp);
    is_valid_host_port(host_port)
}

fn is_valid_host_port(host_port: &str) -> bool {
    if host_port.starts_with('[') {
        let Some(close) = host_port.find(']') else {
            return false;
        };
        if host_port[1..close].parse::<Ipv6Addr>().is_err() {
            return false;
        }
        let after_bracket = &host_port[close + 1..];
        return after_bracket.is_empty()
            || after_bracket.strip_prefix(':').is_some_and(is_valid_port);
    }
    if host_port.contains(['[', ']']) {
        return false;
    }
    if let Some((host, port)) = host_port.rsplit_once(':') {
        return !host.is_empty() && !host.contains(':') && is_valid_port(port);
    }
    !host_port.is_empty()
}

fn is_valid_port(port: &str) -> bool {
    !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) && port.parse::<u16>().is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launcher_allowlist_matches_baseline_cases() {
        assert!(validate_url("https://github.com/w0otdev/V-Notch").0);
        assert!(validate_url("http://example.com/path?a=1").0);
        assert!(validate_url("mailto:support@example.com").0);
        assert_eq!(
            validate_url("ms-settings:batterysaver"),
            (true, UrlPrefixClass::AllowedMsSettings)
        );
        assert_eq!(
            validate_url("MS-SETTINGS:BatterySaver"),
            (true, UrlPrefixClass::AllowedMsSettings)
        );

        for rejected in [
            "",
            "   ",
            "ms-settings:windowsupdate",
            "javascript:alert(1)",
            "vbscript:msgbox(1)",
            "file:///C:/Windows/System32/cmd.exe",
            "data:text/html,<script>alert(1)</script>",
            "/relative/path",
            "https://[::1",
        ] {
            assert!(
                !validate_url(rejected).0,
                "expected reject for {rejected:?}"
            );
        }
    }

    #[test]
    fn launcher_validates_ports_and_ipv6_hosts() {
        assert!(validate_url("https://example.com:443/ok").0);
        assert!(validate_url("https://[::1]/ok").0);
        assert!(validate_url("https://[::1]:8443/ok").0);

        for rejected in [
            "https://example.com:abc",
            "https://example.com:99999",
            "https://example.com:",
            "https://[not-ipv6]",
            "https://[::1]:bad",
            "https://[::1]trailing",
        ] {
            assert!(
                !validate_url(rejected).0,
                "expected reject for {rejected:?}"
            );
        }
    }
}
