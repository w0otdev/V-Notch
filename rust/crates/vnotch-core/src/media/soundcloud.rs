//! `SoundCloud` search HTML link extraction, candidate scoring, and artwork URL normalization.

use crate::foundation::catalog_match::normalize_for_loose_match;

const BLOCKED_ROOT_SEGMENTS: &[&str] = &[
    "search",
    "charts",
    "discover",
    "stream",
    "you",
    "terms",
    "privacy",
    "mobile",
    "upload",
    "signin",
    "login",
    "settings",
    "jobs",
    "blog",
    "developers",
    "pages",
    "playlists",
    "stations",
    "likes",
    "messages",
    "pro",
    "for-artists",
    "popular",
    "tracks",
    "explore",
    "featured",
];

const BLOCKED_SECOND_SEGMENTS: &[&str] = &[
    "sets",
    "tracks",
    "likes",
    "reposts",
    "spotlight",
    "albums",
    "following",
    "followers",
    "popular-tracks",
    "recommended",
    "comments",
    "related",
    "stats",
    "stations",
];

/// Validates `SoundCloud` `(user, slug)` pair against reserved routes and malformed segments.
#[must_use]
pub fn is_valid_track_candidate(user: &str, slug: &str) -> bool {
    if user.trim().is_empty() || slug.trim().is_empty() {
        return false;
    }
    if user.contains('.') || slug.len() < 2 {
        return false;
    }
    let blocked_root = BLOCKED_ROOT_SEGMENTS
        .iter()
        .any(|seg| seg.eq_ignore_ascii_case(user));
    let blocked_second = BLOCKED_SECOND_SEGMENTS
        .iter()
        .any(|seg| seg.eq_ignore_ascii_case(slug));
    !blocked_root && !blocked_second
}

/// Extracts UTF-8 byte `(offset, len)` spans for `href` attributes in `<a>` tags.
#[must_use]
pub fn extract_anchor_href_spans(html: &str) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let lower = html.to_ascii_lowercase();
    let mut pos = 0usize;
    while let Some(rel) = lower[pos..].find("<a") {
        let tag_start = pos + rel;
        let Some(tag_end_rel) = lower[tag_start..].find('>') else {
            break;
        };
        let tag = &html[tag_start..tag_start + tag_end_rel];
        let tag_lower = &lower[tag_start..tag_start + tag_end_rel];
        if let Some((rel_off, len)) = extract_href_attr_span(tag, tag_lower) {
            spans.push((tag_start + rel_off, len));
        }
        pos = tag_start + tag_end_rel + 1;
    }
    spans
}

/// Extracts raw `href` attribute values from `<a>` tags in HTML.
#[must_use]
pub fn extract_anchor_hrefs(html: &str) -> Vec<String> {
    extract_anchor_href_spans(html)
        .into_iter()
        .map(|(off, len)| html[off..off + len].to_string())
        .collect()
}

fn extract_href_attr_span(tag: &str, tag_lower: &str) -> Option<(usize, usize)> {
    let idx = tag_lower.find("href=")?;
    let val_base = idx + 5;
    let rest = &tag[val_base..];
    let first = rest.as_bytes().first().copied()?;
    let (inner_start, raw) = if first == b'"' || first == b'\'' {
        let inner = &rest[1..];
        let end = inner.find(first as char)?;
        (val_base + 1, &inner[..end])
    } else {
        let end = rest
            .find(|c: char| c.is_ascii_whitespace() || c == '>')
            .unwrap_or(rest.len());
        (val_base, &rest[..end])
    };
    let trimmed = raw.trim();
    let lead = raw.len() - raw.trim_start().len();
    Some((inner_start + lead, trimmed.len()))
}

/// Normalizes a relative or absolute `SoundCloud` href into a canonical track URL if valid.
#[must_use]
pub fn extract_track_url(href: &str) -> Option<String> {
    let path = strip_soundcloud_host(href.trim())?;
    let clean_path = path
        .split(['?', '#'])
        .next()
        .unwrap_or("")
        .trim_end_matches('/');
    let mut parts = clean_path.split('/');
    let user = parts.next()?;
    let track = parts.next()?;
    if parts.next().is_some() || !is_valid_track_candidate(user, track) {
        return None;
    }
    Some(format!("https://soundcloud.com/{user}/{track}"))
}

fn strip_soundcloud_host(trimmed: &str) -> Option<&str> {
    if trimmed.is_empty() {
        return None;
    }
    for prefix in [
        "https://soundcloud.com/",
        "http://soundcloud.com/",
        "https://m.soundcloud.com/",
        "http://m.soundcloud.com/",
        "soundcloud.com/",
    ] {
        if let Some(pos) = trimmed.find(prefix) {
            let after = &trimmed[pos + prefix.len()..];
            let end = after
                .find(|c: char| {
                    c.is_ascii_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | ')')
                })
                .unwrap_or(after.len());
            return Some(&after[..end]);
        }
    }
    trimmed
        .strip_prefix('/')
        .filter(|rest| !rest.starts_with('/'))
}

/// Extracts unique normalized `SoundCloud` track URLs from search HTML up to `max_results`.
#[must_use]
pub fn extract_track_urls_from_search_html(html: &str, max_results: usize) -> Vec<String> {
    let limit = if max_results == 0 { 10 } else { max_results };
    let mut out = Vec::new();
    for href in extract_anchor_hrefs(html) {
        if let Some(url) = extract_track_url(&href)
            && !out.iter().any(|existing| existing == &url)
        {
            out.push(url);
            if out.len() >= limit {
                break;
            }
        }
    }
    out
}

/// Sanitizes `SoundCloud` search titles matching `SoundCloudMatching.cpp` (`sc_sanitize_search_text_impl`).
#[must_use]
pub fn sanitize_search_text(value: &str) -> String {
    if value.trim().is_empty() {
        return String::new();
    }
    let replaced = value.replace(['\u{2013}', '\u{2014}'], "-");
    let sv = replaced.trim();
    let pass1 = strip_sc_bracket_noise(sv);
    let mut out = String::with_capacity(pass1.len());
    let mut in_ws = false;
    for ch in pass1.chars() {
        let mapped = if matches!(ch, '[' | ']' | '(' | ')' | '"' | '\'') {
            ' '
        } else {
            ch
        };
        if mapped.is_whitespace() {
            if !in_ws {
                out.push(' ');
                in_ws = true;
            }
        } else {
            out.push(mapped);
            in_ws = false;
        }
    }
    out.trim().to_owned()
}

fn strip_sc_bracket_noise(sv: &str) -> String {
    let chars: Vec<char> = sv.chars().collect();
    let mut out = String::with_capacity(sv.len());
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] == '(' || chars[i] == '[' {
            let mut j = i + 1;
            while j < chars.len() && chars[j] != ')' && chars[j] != ']' {
                j += 1;
            }
            if j < chars.len() {
                let inner: String = chars[i + 1..j].iter().collect();
                if is_sc_bracket_noise(&inner) {
                    out.push(' ');
                    i = j + 1;
                    continue;
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn is_sc_bracket_noise(inner: &str) -> bool {
    let t = inner.trim();
    let lower = t.to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix("official").map(str::trim_start)
        && !t[8..].starts_with(|c: char| !c.is_whitespace())
    {
        return matches!(rest, "audio" | "video" | "music video" | "lyric video");
    }
    if let Some(after) = lower.strip_prefix("prod") {
        let tail = after.strip_prefix('.').unwrap_or(after);
        return tail.starts_with(char::is_whitespace) && !tail.trim().is_empty();
    }
    if let Some(rest) = lower.strip_prefix("free").map(str::trim_start)
        && !t[4..].starts_with(|c: char| !c.is_whitespace())
    {
        return matches!(rest, "dl" | "download");
    }
    false
}

/// Scores `(user, slug)` URL tokens against normalized `(norm_title, norm_artist)` (`SoundCloudMatching.cpp`).
#[must_use]
pub fn score_user_slug_against_target(
    user: &str,
    slug: &str,
    norm_title: &str,
    norm_artist: &str,
) -> i32 {
    let norm_slug = normalize_for_loose_match(&slug.to_lowercase());
    let norm_user = normalize_for_loose_match(&user.to_lowercase());
    let mut score = if norm_title.is_empty() || norm_slug.is_empty() {
        0
    } else if norm_slug == norm_title {
        8
    } else if (norm_title.len() >= 3 && norm_slug.contains(norm_title))
        || (norm_slug.len() >= 4
            && (norm_slug.contains(' ') || norm_slug.len() * 2 >= norm_title.len())
            && norm_title.contains(&norm_slug))
    {
        5
    } else {
        norm_title
            .split_whitespace()
            .filter(|tok| tok.len() >= 3 && norm_slug.contains(tok))
            .count()
            .try_into()
            .unwrap_or(0)
    };
    let meaningful_artist =
        !norm_artist.is_empty() && !matches!(norm_artist, "soundcloud" | "browser" | "unknown");
    if meaningful_artist
        && norm_user.len() >= 2
        && (norm_user == norm_artist
            || (norm_artist.len() >= 2 && norm_user.contains(norm_artist))
            || (norm_user.len() >= 3 && norm_artist.contains(&norm_user)))
    {
        score += 3;
    }
    score
}

/// Candidate metadata comparison input for [`score_candidate`].
#[derive(Debug, Clone, Copy)]
pub struct SoundcloudCandidate<'a> {
    /// Expected track title.
    pub target_title: &'a str,
    /// Expected artist name.
    pub target_artist: &'a str,
    /// Candidate `SoundCloud` track title.
    pub candidate_title: &'a str,
    /// Candidate `SoundCloud` uploader/author name.
    pub candidate_author: &'a str,
}

/// Scores how well a `SoundCloud` candidate matches the target title and artist.
#[must_use]
pub fn score_candidate(cand: SoundcloudCandidate<'_>) -> i32 {
    let t_title = normalize_for_loose_match(cand.target_title);
    let c_title = normalize_for_loose_match(cand.candidate_title);
    if t_title.is_empty() || c_title.is_empty() {
        return 0;
    }
    let mut score = if c_title == t_title {
        70
    } else if c_title.contains(&t_title) || t_title.contains(&c_title) {
        45
    } else {
        token_overlap_score(&t_title, &c_title) / 2
    };

    let t_artist = normalize_for_loose_match(cand.target_artist);
    let c_author = normalize_for_loose_match(cand.candidate_author);
    if !t_artist.is_empty() {
        if !c_author.is_empty() && (c_author == t_artist || c_author.contains(&t_artist)) {
            score += 30;
        } else if c_title.contains(&t_artist) {
            score += 20;
        } else if t_artist.contains(&c_author) && !c_author.is_empty() {
            score += 15;
        }
    }
    score
}

/// Returns `true` when `oEmbed` title/author satisfies the minimum match score (`>= 60`).
#[must_use]
pub fn is_oembed_match(cand: SoundcloudCandidate<'_>) -> bool {
    score_candidate(cand) >= 60
}

/// Unescapes JSON-escaped `SoundCloud` artwork URLs (`\/` -> `/`, `\u0026` -> `&`).
#[must_use]
pub fn normalize_artwork_url(url: &str) -> String {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    trimmed
        .replace("\\/", "/")
        .replace("\\u0026", "&")
        .replace("\\u002F", "/")
        .replace("\\u002f", "/")
}

/// Returns `true` when `url` is an HTTPS `*.sndcdn.com` or `*.soundcloud.com` artwork URL.
#[must_use]
pub fn is_trusted_artwork_url(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.is_empty()
        || trimmed
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
    {
        return false;
    }
    let Some(rest) = trimmed.get(8..).filter(|_| {
        trimmed
            .as_bytes()
            .get(..8)
            .is_some_and(|p| p.eq_ignore_ascii_case(b"https://"))
    }) else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return false;
    }
    let host = match authority.split_once(':') {
        Some((h, "443")) => h,
        Some(_) => return false,
        None => authority,
    };
    is_trusted_soundcloud_host(host)
}

fn is_trusted_soundcloud_host(host: &str) -> bool {
    let lower = host.to_ascii_lowercase();
    lower == "sndcdn.com"
        || lower.ends_with(".sndcdn.com")
        || lower == "soundcloud.com"
        || lower.ends_with(".soundcloud.com")
}

/// Upgrades legacy `SoundCloud` artwork thumbnail suffixes (`-large`, `-t50x50`, etc.) to `-t500x500`.
#[must_use]
pub fn upgrade_artwork_url_high_res(url: &str) -> String {
    let clean = normalize_artwork_url(url);
    if clean.is_empty() {
        return String::new();
    }
    for suffix in [
        "-large.",
        "-t50x50.",
        "-badge.",
        "-small.",
        "-tiny.",
        "-mini.",
        "-t120x120.",
        "-t200x200.",
        "-t300x300.",
    ] {
        if clean.contains(suffix) {
            return clean.replace(suffix, "-t500x500.");
        }
    }
    clean
}

fn token_overlap_score(a: &str, b: &str) -> i32 {
    let a_tokens: Vec<&str> = a.split_whitespace().collect();
    let b_tokens: Vec<&str> = b.split_whitespace().collect();
    if a_tokens.is_empty() || b_tokens.is_empty() {
        return 0;
    }
    let matches = a_tokens.iter().filter(|tok| b_tokens.contains(tok)).count();
    let total = a_tokens.len().max(b_tokens.len());
    i32::try_from((matches * 100) / total).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_and_filters_soundcloud_track_urls() {
        let html = r#"
            <a href="/discover">Discover</a>
            <a href="/artist-one/sets/my-ep">Set</a>
            <a href="/artist-one/cool-song?in=discover">Track 1</a>
            <a href="https://soundcloud.com/artist-two/another-track#t=10">Track 2</a>
        "#;
        let urls = extract_track_urls_from_search_html(html, 5);
        assert_eq!(
            urls,
            vec![
                "https://soundcloud.com/artist-one/cool-song".to_string(),
                "https://soundcloud.com/artist-two/another-track".to_string(),
            ]
        );
    }

    #[test]
    fn scores_oembed_candidate_and_upgrades_artwork_url() {
        assert!(is_oembed_match(SoundcloudCandidate {
            target_title: "Midnight City",
            target_artist: "M83",
            candidate_title: "M83 - Midnight City",
            candidate_author: "M83 Official",
        }));
        assert_eq!(
            normalize_artwork_url(r"https:\/\/i1.sndcdn.com\/artworks-abc-large.jpg?a=1\u0026b=2"),
            "https://i1.sndcdn.com/artworks-abc-large.jpg?a=1&b=2"
        );
        assert_eq!(
            upgrade_artwork_url_high_res("https://i1.sndcdn.com/artworks-abc-large.jpg"),
            "https://i1.sndcdn.com/artworks-abc-t500x500.jpg"
        );
        assert!(is_trusted_artwork_url(
            "https://i1.sndcdn.com/artworks-abc-t500x500.jpg"
        ));
        assert!(is_trusted_artwork_url("https://a1.soundcloud.com/art.jpg"));
        assert!(!is_trusted_artwork_url(
            "http://i1.sndcdn.com/artworks-abc.jpg"
        ));
        assert!(!is_trusted_artwork_url(
            "https://evil-sndcdn.com/artworks-abc.jpg"
        ));
        assert!(!is_trusted_artwork_url(
            "https://i1.sndcdn.com@evil.test/art.jpg"
        ));
    }
}
