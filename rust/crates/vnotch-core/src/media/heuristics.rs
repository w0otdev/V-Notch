//! Track heuristics, published-track matching, source caching, window activation, and thumbnail planning.

use serde::{Deserialize, Serialize};

use super::platform::{contains_icase, is_browser_app};
use crate::foundation::catalog_match::normalize_for_loose_match;
use crate::lyrics::BoundedLruCache;

/// Builds canonical lowercase `"track|artist"` identity key (`MediaHeuristics.BuildTrackIdentity`).
#[must_use]
pub fn build_track_identity(track: &str, artist: &str) -> String {
    format!(
        "{track_low}|{artist_low}",
        track_low = track.trim().to_lowercase(),
        artist_low = artist.trim().to_lowercase(),
    )
}

/// Resolves the session override key (`session_key` if non-blank, else non-browser `app_id`).
#[must_use]
pub fn build_source_override_key(session_key: &str, app_id: &str) -> String {
    if !session_key.trim().is_empty() {
        return session_key.to_owned();
    }
    if is_browser_app(app_id) {
        String::new()
    } else {
        app_id.to_owned()
    }
}

/// Checks if a normalized track title is contained in a normalized window title.
#[must_use]
pub fn is_track_compatible_with_window_title(track: &str, title: &str) -> bool {
    if track.trim().is_empty() || title.trim().is_empty() {
        return false;
    }
    let norm_track = normalize_for_loose_match(track);
    let norm_title = normalize_for_loose_match(title);
    !norm_track.is_empty() && norm_title.contains(&norm_track)
}

/// Returns `true` if `app_id` belongs to V-Notch itself (`MediaHeuristics.IsIgnoredSourceApp`).
#[must_use]
pub fn is_ignored_source_app(app_id: &str) -> bool {
    !app_id.trim().is_empty()
        && (contains_icase(app_id, "V-Notch") || contains_icase(app_id, "vnotch"))
}

/// Returns `true` if `url` appears to be a default `SoundCloud` avatar/placeholder image.
#[must_use]
pub fn is_likely_soundcloud_placeholder_url(url: &str) -> bool {
    if url.trim().is_empty() {
        return true;
    }
    let norm = url
        .replace("\\u0026", "&")
        .replace("\\/", "/")
        .to_lowercase();
    norm.contains("default_avatar")
        || norm.contains("/images/default_")
        || norm.contains("default-soundcloud")
        || norm.contains("/avatars-")
}

/// Replaces parenthetical/bracket delimiters with `" - "` for Spotify track comparison.
#[must_use]
pub fn normalize_track_for_comparison(text: &str) -> String {
    text.replace(" (", " - ")
        .replace('(', " - ")
        .replace(')', "")
        .replace(" [", " - ")
        .replace('[', " - ")
        .replace(']', "")
        .trim()
        .to_owned()
}

/// Truncates a track name before the first `(` or `[` annotation.
#[must_use]
pub fn extract_core_track_name(track: &str) -> &str {
    let p = track.find('(').filter(|&i| i > 0);
    let b = track.find('[').filter(|&i| i > 0);
    let cut = match (p, b) {
        (Some(pi), Some(bi)) => Some(pi.min(bi)),
        (Some(pi), None) => Some(pi),
        (None, Some(bi)) => Some(bi),
        (None, None) => None,
    };
    cut.map_or(track, |idx| track[..idx].trim())
}

/// Returns `true` if Spotify window `title` contains `track` directly, normalized, or by core name.
#[must_use]
pub fn spotify_title_contains_track(title: &str, track: &str) -> bool {
    if title.is_empty() || track.is_empty() {
        return false;
    }
    if contains_icase(title, track) {
        return true;
    }
    let norm_track = normalize_track_for_comparison(track);
    let norm_title = normalize_track_for_comparison(title);
    if contains_icase(&norm_title, &norm_track) {
        return true;
    }
    let core = extract_core_track_name(track);
    core.chars().count() >= 3 && contains_icase(title, core)
}

/// Snapshot of the last published track used by [`PublishedTrackMatcher`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PublishedTrackSnapshot {
    /// Canonical `"track|artist"` key.
    pub track_identity: String,
    /// Track-only `"track|"` key.
    pub track_only_identity: String,
    /// Source app AUMID.
    pub app_id: String,
    /// Session instance key.
    pub session_key: String,
}

/// Expected track query for [`is_same_published_track`].
#[derive(Debug, Clone, Copy)]
pub struct PublishedTrackQuery<'a> {
    /// Expected track title.
    pub track: &'a str,
    /// Expected artist name.
    pub artist: &'a str,
    /// Expected source app AUMID.
    pub app_id: &'a str,
    /// Expected session instance key.
    pub session_key: &'a str,
}

/// Returns `true` if a source cache entry matches `expected_source` (ASCII case-insensitive).
#[must_use]
pub fn source_cache_matches_source(cached_source: &str, expected_source: &str) -> bool {
    cached_source.eq_ignore_ascii_case(expected_source)
}

/// Bounded O(1) LRU track->platform source cache with JSON serialization (`MediaSourceCache`).
pub struct MediaSourceCacheStore {
    lru: BoundedLruCache<String, String>,
}

impl MediaSourceCacheStore {
    /// Creates a bounded source cache with `capacity` (defaults to `500` when `capacity <= 0`).
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        Self {
            lru: BoundedLruCache::new(if capacity == 0 { 500 } else { capacity }),
        }
    }

    /// Number of entries currently stored.
    #[must_use]
    pub fn len(&self) -> usize {
        self.lru.len()
    }

    /// Returns `true` when empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.lru.is_empty()
    }

    /// Sets both full identity and track-only identity keys to `source` (`MediaSourceCache.SetBoth`).
    pub fn set_both(&mut self, full_key: &str, track_only_key: &str, source: &str) {
        if source.is_empty() {
            return;
        }
        if !full_key.is_empty() {
            self.lru.insert(full_key.to_owned(), source.to_owned());
        }
        if !track_only_key.is_empty() {
            self.lru
                .insert(track_only_key.to_owned(), source.to_owned());
        }
    }

    /// Checks whether either `full_key` or `track_only_key` resolves to `expected_source`.
    pub fn has_source(
        &mut self,
        full_key: &str,
        track_only_key: &str,
        expected_source: &str,
    ) -> bool {
        if !full_key.is_empty()
            && let Some(src) = self.lru.get(&full_key.to_owned())
            && source_cache_matches_source(src, expected_source)
        {
            return true;
        }
        if !track_only_key.is_empty()
            && let Some(src) = self.lru.get(&track_only_key.to_owned())
            && source_cache_matches_source(src, expected_source)
        {
            return true;
        }
        false
    }

    /// Clears all cached entries.
    pub fn clear(&mut self) {
        self.lru.clear();
    }

    /// Loads entries from JSON while preserving entry order in the LRU cache.
    pub fn load_json(&mut self, json: &str) {
        self.lru.clear();
        let mut de = serde_json::Deserializer::from_str(json);
        let _ = serde::Deserializer::deserialize_map(&mut de, OrderedLruVisitor(&mut self.lru));
    }
}

struct OrderedLruVisitor<'a>(&'a mut BoundedLruCache<String, String>);

impl<'de> serde::de::Visitor<'de> for OrderedLruVisitor<'_> {
    type Value = ();

    fn expecting(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("a JSON object mapping track keys to source names")
    }

    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        while let Some((k, v)) = map.next_entry::<String, String>()? {
            self.0.insert(k, v);
        }
        Ok(())
    }
}

/// Normalizes a window or tab title for activation scoring (`MediaWindowActivator.NormalizeTitle`).
#[must_use]
pub fn activator_normalize_title(value: &str) -> String {
    if value.trim().is_empty() {
        return String::new();
    }
    let mut out = String::with_capacity(value.len());
    let mut in_ws = false;
    for ch in value.chars() {
        if ch.is_whitespace() {
            if !out.is_empty() {
                in_ws = true;
            }
        } else {
            if in_ws {
                out.push(' ');
                in_ws = false;
            }
            for lc in ch.to_lowercase() {
                out.push(lc);
            }
        }
    }
    out
}

/// Normalizes a media track title and strips trailing `" - <source>"`.
#[must_use]
pub fn activator_normalize_media_title(value: &str, source: &str) -> String {
    let mut title = activator_normalize_title(value);
    let platform = activator_normalize_title(source);
    if !platform.is_empty() {
        let suffix = format!(" - {platform}");
        if title.ends_with(&suffix) {
            title.truncate(title.len() - suffix.len());
        }
    }
    title
}

/// Inputs for `ThumbnailFetchPlanner::classify_sources`.
#[allow(
    clippy::struct_excessive_bools,
    reason = "Planner input aggregates discrete source capability and override flags"
)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThumbnailSourceInputs {
    /// True if classified platform is `YouTube`.
    pub platform_is_youtube: bool,
    /// True if classified platform is `Browser`.
    pub platform_is_browser: bool,
    /// True if classified platform is `SoundCloud`.
    pub platform_is_soundcloud: bool,
    /// True if source app AUMID is present.
    pub has_source_app: bool,
    /// True if heuristics classify the browser media as likely `YouTube`.
    pub is_likely_youtube: bool,
    /// True if a `SoundCloud` session override is active.
    pub has_soundcloud_session_override: bool,
    /// True if a visible browser window has a `YouTube` tab open.
    pub browser_has_youtube_tab_open: bool,
    /// True if a non-empty track title is available.
    pub has_track: bool,
    /// True if SMTC thumbnail is absent or placeholder.
    pub thumbnail_is_null_or_placeholder: bool,
}

/// Planned thumbnail lookup eligibility flags.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThumbnailSourcePlan {
    /// Whether `YouTube` thumbnail lookup should be attempted.
    pub is_potential_youtube: bool,
    /// Whether `SoundCloud` thumbnail lookup should be attempted.
    pub is_potential_soundcloud: bool,
}

/// Classifies whether a browser/media track should probe `YouTube` or `SoundCloud` thumbnails.
#[must_use]
pub const fn classify_thumbnail_sources(x: &ThumbnailSourceInputs) -> ThumbnailSourcePlan {
    let is_potential_youtube =
        x.platform_is_youtube || (x.platform_is_browser && x.is_likely_youtube);
    let probe_sc = x.platform_is_browser
        && !x.is_likely_youtube
        && !x.browser_has_youtube_tab_open
        && x.has_track
        && (x.thumbnail_is_null_or_placeholder || x.has_soundcloud_session_override);
    let is_potential_soundcloud = x.platform_is_soundcloud || probe_sc;
    ThumbnailSourcePlan {
        is_potential_youtube,
        is_potential_soundcloud,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heuristics_cache_and_thumbnail_plan_match_expected() {
        assert_eq!(
            build_track_identity("Hello World!", "Artist"),
            "hello world!|artist"
        );
        assert_eq!(build_track_identity("", ""), "|");
        assert_eq!(build_source_override_key("sess-1", "chrome.exe"), "sess-1");
        assert_eq!(build_source_override_key("", "chrome.exe"), "");
        assert!(is_ignored_source_app("V-Notch.exe"));
        assert!(!is_ignored_source_app("Spotify.exe"));
        assert!(is_likely_soundcloud_placeholder_url(
            "https://a1.sndcdn.com/images/default_avatar_large.png"
        ));
        assert!(!is_likely_soundcloud_placeholder_url(
            "https://i1.sndcdn.com/artworks-123-t500x500.jpg"
        ));
        assert!(spotify_title_contains_track(
            "Daft Punk - One More Time (Radio Edit)",
            "One More Time"
        ));

        let mut cache = MediaSourceCacheStore::new(2);
        cache.set_both("t1|a1", "t1|", "Spotify");
        assert_eq!(cache.len(), 2);
        cache.set_both("t2|a2", "", "YouTube");
        assert_eq!(cache.len(), 2);
        assert!(!cache.has_source("t1|a1", "", "Spotify"));
        assert!(cache.has_source("", "t1|", "Spotify"));
        assert!(cache.has_source("t2|a2", "", "YouTube"));

        let plan = classify_thumbnail_sources(&ThumbnailSourceInputs {
            platform_is_browser: true,
            has_track: true,
            thumbnail_is_null_or_placeholder: true,
            ..ThumbnailSourceInputs::default()
        });
        assert!(!plan.is_potential_youtube);
        assert!(plan.is_potential_soundcloud);
    }
}
