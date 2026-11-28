//! `SoundCloud` search HTML link extraction, candidate scoring, and artwork URL normalization.

use crate::foundation::catalog_match::normalize_for_loose_match;

const BLOCKED_ROOT_SEGMENTS: &[&str] = &[
    "discover",
    "search",
    "upload",
    "signin",
    "signup",
    "charts",
    "people",
    "pages",
    "terms-of-use",
    "imprint",
    "jobs",
    "mobile",
    "pro",
    "you",
    "stream",
    "stations",
];

const BLOCKED_SECOND_SEGMENTS: &[&str] = &[
    "sets",
    "likes",
    "reposts",
    "following",
    "followers",
    "albums",
    "tracks",
    "popular-tracks",
    "comments",
    "recommended",
];

/// Extracts raw `href` attribute values from `<a>` tags in HTML.
#[must_use]
pub fn extract_anchor_hrefs(html: &str) -> Vec<String> {
    let mut hrefs = Vec::new();
    let lower = html.to_ascii_lowercase();
    let mut pos = 0usize;
    while let Some(rel) = lower[pos..].find("<a") {
        let tag_start = pos + rel;
        let Some(tag_end_rel) = lower[tag_start..].find('>') else {
            break;
        };
        let tag = &html[tag_start..tag_start + tag_end_rel];
        let tag_lower = &lower[tag_start..tag_start + tag_end_rel];
        if let Some(href) = extract_href_attr(tag, tag_lower) {
            hrefs.push(href);
        }
        pos = tag_start + tag_end_rel + 1;
    }
    hrefs
}

fn extract_href_attr(tag: &str, tag_lower: &str) -> Option<String> {
    let idx = tag_lower.find("href=")?;
    let rest = &tag[idx + 5..];
    let first = rest.as_bytes().first().copied()?;
    if first == b'"' || first == b'\'' {
        let q = first as char;
        let inner = &rest[1..];
        let end = inner.find(q)?;
        return Some(inner[..end].trim().to_string());
    }
    let end = rest
        .find(|c: char| c.is_ascii_whitespace() || c == '>')
        .unwrap_or(rest.len());
    Some(rest[..end].trim().to_string())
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
    if parts.next().is_some() || user.is_empty() || track.is_empty() {
        return None;
    }
    let blocked_root = BLOCKED_ROOT_SEGMENTS
        .iter()
        .any(|seg| seg.eq_ignore_ascii_case(user));
    let blocked_second = BLOCKED_SECOND_SEGMENTS
        .iter()
        .any(|seg| seg.eq_ignore_ascii_case(track));
    if blocked_root || blocked_second {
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
    }
}
