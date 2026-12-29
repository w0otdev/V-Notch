//! Media platform classification, browser/PiP detection, and window-title parsing.

use serde::{Deserialize, Serialize};

use crate::foundation::catalog_match::{clean_artist_span, normalize_for_loose_match};
use crate::media::youtube::is_youtube_music_url;

/// Known media playback platforms (preserving retired IDs 6 and 7 as `Unknown`).
#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum MediaPlatform {
    /// Unknown or unclassified platform.
    #[default]
    Unknown = 0,
    /// Spotify desktop or web player.
    Spotify = 1,
    /// `YouTube` video.
    YouTube = 2,
    /// `SoundCloud`.
    SoundCloud = 3,
    /// Apple Music.
    AppleMusic = 4,
    /// Generic web browser session.
    Browser = 5,
    /// Instagram video/reels.
    Instagram = 8,
    /// Twitter / X video.
    Twitter = 9,
    /// Twitch stream/VOD.
    Twitch = 10,
    /// Discord / Vesktop voice or media.
    Discord = 11,
    /// Netflix.
    Netflix = 12,
    /// TIDAL.
    Tidal = 13,
    /// Deezer.
    Deezer = 14,
    /// Bandcamp.
    Bandcamp = 15,
    /// Bilibili.
    Bilibili = 16,
    /// Vimeo.
    Vimeo = 17,
    /// `YouTube Music` web and desktop players.
    YouTubeMusic = 18,
}

impl MediaPlatform {
    /// Converts a raw ABI `i32` discriminant into [`MediaPlatform`], defaulting unknown IDs to `Unknown`.
    #[must_use]
    pub const fn from_raw(raw: i32) -> Self {
        match raw {
            1 => Self::Spotify,
            2 => Self::YouTube,
            3 => Self::SoundCloud,
            4 => Self::AppleMusic,
            5 => Self::Browser,
            8 => Self::Instagram,
            9 => Self::Twitter,
            10 => Self::Twitch,
            11 => Self::Discord,
            12 => Self::Netflix,
            13 => Self::Tidal,
            14 => Self::Deezer,
            15 => Self::Bandcamp,
            16 => Self::Bilibili,
            17 => Self::Vimeo,
            18 => Self::YouTubeMusic,
            _ => Self::Unknown,
        }
    }

    /// Both players use the same video IDs and thumbnail service.
    #[must_use]
    pub const fn is_youtube(self) -> bool {
        matches!(self, Self::YouTube | Self::YouTubeMusic)
    }

    /// Music players share selection priority and switch hysteresis on desktop and web.
    #[must_use]
    pub const fn is_dedicated_music(self) -> bool {
        matches!(
            self,
            Self::Spotify | Self::AppleMusic | Self::Tidal | Self::YouTubeMusic
        )
    }

    /// Returns `true` for web/browser video & audio streaming platforms with sparse SMTC position updates.
    #[must_use]
    pub const fn uses_web_timeline(self) -> bool {
        matches!(
            self,
            Self::YouTube
                | Self::YouTubeMusic
                | Self::SoundCloud
                | Self::Browser
                | Self::Instagram
                | Self::Twitter
                | Self::Twitch
                | Self::Netflix
                | Self::Bilibili
                | Self::Vimeo
        )
    }

    /// Converts a platform enum to its canonical display string.
    #[must_use]
    pub const fn to_display_string(self) -> &'static str {
        match self {
            Self::Unknown => "",
            Self::Spotify => "Spotify",
            Self::YouTube => "YouTube",
            Self::YouTubeMusic => "YouTube Music",
            Self::SoundCloud => "SoundCloud",
            Self::AppleMusic => "Apple Music",
            Self::Browser => "Browser",
            Self::Instagram => "Instagram",
            Self::Twitter => "Twitter",
            Self::Twitch => "Twitch",
            Self::Discord => "Discord",
            Self::Netflix => "Netflix",
            Self::Tidal => "TIDAL",
            Self::Deezer => "Deezer",
            Self::Bandcamp => "Bandcamp",
            Self::Bilibili => "Bilibili",
            Self::Vimeo => "Vimeo",
        }
    }

    const PARSE_PLATFORM_TABLE: [(&'static str, Self); 18] = [
        ("spotify", Self::Spotify),
        ("youtube", Self::YouTube),
        ("youtube music", Self::YouTubeMusic),
        ("youtubemusic", Self::YouTubeMusic),
        ("soundcloud", Self::SoundCloud),
        ("apple music", Self::AppleMusic),
        ("browser", Self::Browser),
        ("instagram", Self::Instagram),
        ("twitter", Self::Twitter),
        ("twitch", Self::Twitch),
        ("discord", Self::Discord),
        ("vesktop", Self::Discord),
        ("netflix", Self::Netflix),
        ("tidal", Self::Tidal),
        ("deezer", Self::Deezer),
        ("bandcamp", Self::Bandcamp),
        ("bilibili", Self::Bilibili),
        ("vimeo", Self::Vimeo),
    ];

    /// Parses a platform from its display/source string (case-insensitive).
    #[must_use]
    pub fn parse(val: &str) -> Self {
        if val.is_empty() {
            return Self::Unknown;
        }
        Self::PARSE_PLATFORM_TABLE
            .iter()
            .find(|(name, _)| val.eq_ignore_ascii_case(name))
            .map_or(Self::Unknown, |(_, plat)| *plat)
    }
}

const BROWSER_APP_PATTERNS: [&str; 23] = [
    "Chrome",
    "Edge",
    "Firefox",
    "MS-Edge",
    "msedge",
    "Opera",
    "Brave",
    "Vivaldi",
    "Coccoc",
    "Arc",
    "Sidekick",
    "Zen",
    "Thorium",
    "Waterfox",
    "Floorp",
    "Librewolf",
    "Chromium",
    "Whale",
    "Yandex",
    "Wavebox",
    "Helium",
    "Supermium",
    "Browser",
];

const KNOWN_BROWSER_PROCESSES: [&str; 21] = [
    "chrome",
    "msedge",
    "firefox",
    "brave",
    "opera",
    "vivaldi",
    "zen",
    "arc",
    "coccoc",
    "sidekick",
    "thorium",
    "waterfox",
    "floorp",
    "librewolf",
    "chromium",
    "whale",
    "yandex",
    "wavebox",
    "helium",
    "supermium",
    "browser",
];

const TITLE_SEPARATORS: [&str; 50] = [
    " | YouTube Music",
    " - YouTube",
    " \u{2013} YouTube",
    " | Listen online for free on SoundCloud",
    " | Free Listening on SoundCloud",
    " | Stream on SoundCloud",
    " on SoundCloud",
    " - SoundCloud",
    " \u{2013} SoundCloud",
    " | SoundCloud",
    " / X",
    " \u{2022} Instagram",
    " - Apple Music",
    " \u{2013} Apple Music",
    " - Twitch",
    " \u{2013} Twitch",
    " | Twitch",
    " \u{2022} Twitch",
    " - Discord",
    " \u{2013} Discord",
    " | Discord",
    " \u{2022} Discord",
    " - TIDAL",
    " \u{2013} TIDAL",
    " - Deezer",
    " \u{2013} Deezer",
    " | Bandcamp",
    " - Netflix",
    " \u{2013} Netflix",
    " _哔哩哔哩_bilibili",
    " - 哔哩哔哩",
    " - bilibili",
    " on Vimeo",
    " - Crunchyroll",
    " \u{2013} Crunchyroll",
    " - Google Chrome",
    " - Microsoft\u{200B} Edge",
    " - Microsoft Edge",
    " - Mozilla Firefox",
    " - Opera",
    " - Brave",
    " - Vivaldi",
    " - Cốc Cốc",
    " - Arc",
    " - Sidekick",
    " - Zen Browser",
    " - Zen",
    " - Thorium",
    " - Waterfox",
    " - Floorp",
];

const MORE_TITLE_SEPARATORS: [&str; 3] = [" - Yandex", " - Browser", " \u{2013} Current browser"];

/// Case-insensitive substring search over UTF-8 strings (exact ASCII fast path + Unicode fallback).
#[must_use]
pub fn contains_icase(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    if haystack.is_ascii() && needle.is_ascii() {
        let hb = haystack.as_bytes();
        let nb = needle.as_bytes();
        return hb.len() >= nb.len() && hb.windows(nb.len()).any(|w| w.eq_ignore_ascii_case(nb));
    }
    let h_low = haystack.to_lowercase();
    let n_low = needle.to_lowercase();
    h_low.contains(&n_low)
}

/// Case-insensitive byte-index search returning the start byte offset in `haystack`.
#[must_use]
pub fn find_icase(haystack: &str, needle: &str) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    if needle.is_ascii() {
        let hb = haystack.as_bytes();
        let nb = needle.as_bytes();
        if nb.len() > hb.len() {
            return None;
        }
        return (0..=(hb.len() - nb.len())).find(|&i| hb[i..i + nb.len()].eq_ignore_ascii_case(nb));
    }
    let n_chars: Vec<char> = needle.to_lowercase().chars().collect();
    if n_chars.is_empty() {
        return Some(0);
    }
    let h_indices: Vec<(usize, char)> = haystack
        .char_indices()
        .flat_map(|(b, c)| c.to_lowercase().map(move |lc| (b, lc)))
        .collect();
    if n_chars.len() > h_indices.len() {
        return None;
    }
    for i in 0..=(h_indices.len() - n_chars.len()) {
        if h_indices[i..i + n_chars.len()]
            .iter()
            .zip(&n_chars)
            .all(|((_, a), b)| a == b)
        {
            return Some(h_indices[i].0);
        }
    }
    None
}

/// Returns `true` if `app_id` matches a known browser AUMID/executable pattern.
#[must_use]
pub fn is_browser_app(app_id: &str) -> bool {
    !app_id.is_empty()
        && BROWSER_APP_PATTERNS
            .iter()
            .any(|p| contains_icase(app_id, p))
}

/// Returns `true` when timeline progress should use browser/web staleness & backward jitter tolerances.
#[must_use]
pub fn is_browser_progress_source(
    platform: MediaPlatform,
    has_youtube_id: bool,
    source_app_id: &str,
) -> bool {
    platform.uses_web_timeline()
        || has_youtube_id
        || contains_icase(source_app_id, "youtube")
        || is_browser_app(source_app_id)
}

/// Returns `true` when the logical media session instance switched (excluding initial empty state).
#[must_use]
pub fn has_logical_session_changed(
    last_app_id: &str,
    last_instance_key: &str,
    current_app_id: &str,
    current_instance_key: &str,
) -> bool {
    if last_app_id.is_empty() && last_instance_key.is_empty() {
        return false;
    }
    if !last_instance_key.is_empty() && !current_instance_key.is_empty() {
        return !last_instance_key.eq_ignore_ascii_case(current_instance_key);
    }
    !last_app_id.eq_ignore_ascii_case(current_app_id)
}

/// Returns `true` if `process_name` (with or without `.exe`) is a known browser executable.
#[must_use]
pub fn is_known_browser_process(process_name: &str) -> bool {
    let trimmed = process_name.trim();
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    let cleaned = lower.strip_suffix(".exe").unwrap_or(&lower);
    KNOWN_BROWSER_PROCESSES.contains(&cleaned)
}

/// Classifies a platform from an SMTC `SourceAppUserModelId` (`PlatformDetector.DetectFromAppId`).
#[must_use]
pub fn detect_from_app_id(app_id: &str) -> MediaPlatform {
    if app_id.is_empty() {
        return MediaPlatform::Unknown;
    }
    if is_youtube_music_app(app_id) {
        MediaPlatform::YouTubeMusic
    } else if contains_icase(app_id, "Spotify") {
        MediaPlatform::Spotify
    } else if contains_icase(app_id, "Discord") || contains_icase(app_id, "Vesktop") {
        MediaPlatform::Discord
    } else if contains_icase(app_id, "Twitch") {
        MediaPlatform::Twitch
    } else if contains_icase(app_id, "TIDAL") {
        MediaPlatform::Tidal
    } else if contains_icase(app_id, "Deezer") {
        MediaPlatform::Deezer
    } else {
        MediaPlatform::Unknown
    }
}

fn is_youtube_music_app(app_id: &str) -> bool {
    [
        "YouTube Music",
        "YouTubeMusic",
        "youtube-music",
        "music.youtube.com",
    ]
    .iter()
    .any(|name| contains_icase(app_id, name))
}

/// Result of `MediaSourceClassifier::classify_app_id`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AppIdClassification {
    /// Classified media platform.
    pub platform: MediaPlatform,
    /// Whether Spotify is actively playing/owning the session.
    pub is_spotify_playing: bool,
    /// Whether the dedicated player app should be marked as running.
    pub set_running: bool,
}

/// Classifies an SMTC `SourceAppUserModelId` with Spotify/Music/Browser flags (`MediaSourceClassifier`).
const APP_ID_PLATFORM_TABLE: [(&str, MediaPlatform); 7] = [
    ("Spotify", MediaPlatform::Spotify),
    ("YouTube", MediaPlatform::YouTube),
    ("Discord", MediaPlatform::Discord),
    ("Vesktop", MediaPlatform::Discord),
    ("Twitch", MediaPlatform::Twitch),
    ("TIDAL", MediaPlatform::Tidal),
    ("Deezer", MediaPlatform::Deezer),
];

/// Classifies a Windows AUMID / process identifier and Spotify/running hints.
#[must_use]
pub fn classify_app_id(app_id: &str) -> AppIdClassification {
    if app_id.is_empty() {
        return AppIdClassification {
            platform: MediaPlatform::Unknown,
            is_spotify_playing: false,
            set_running: false,
        };
    }
    if is_youtube_music_app(app_id) {
        return AppIdClassification {
            platform: MediaPlatform::YouTubeMusic,
            is_spotify_playing: false,
            set_running: true,
        };
    }
    if let Some((_, plat)) = APP_ID_PLATFORM_TABLE
        .iter()
        .find(|(tok, _)| contains_icase(app_id, tok))
    {
        return AppIdClassification {
            platform: *plat,
            is_spotify_playing: *plat == MediaPlatform::Spotify,
            set_running: true,
        };
    }
    let is_apple_music = !is_browser_app(app_id)
        && (contains_icase(app_id, "Music")
            || contains_icase(app_id, "Apple")
            || contains_icase(app_id, "AppleMusic"));
    AppIdClassification {
        platform: if is_apple_music {
            MediaPlatform::AppleMusic
        } else {
            MediaPlatform::Browser
        },
        is_spotify_playing: false,
        set_running: is_apple_music,
    }
}

/// Refines a browser session platform from metadata strings (`MediaSourceClassifier.RefineFromMetadata`).
#[must_use]
pub fn detect_platform_from_metadata(title: &str, artist: &str, album: &str) -> MediaPlatform {
    let (t, a, al) = (
        title.to_lowercase(),
        artist.to_lowercase(),
        album.to_lowercase(),
    );
    if let Some(plat) = detect_primary_meta_platform(&t, &a, &al) {
        return plat;
    }
    [
        ("discord", MediaPlatform::Discord),
        ("soundcloud", MediaPlatform::SoundCloud),
        ("tidal", MediaPlatform::Tidal),
        ("deezer", MediaPlatform::Deezer),
        ("bandcamp", MediaPlatform::Bandcamp),
        ("netflix", MediaPlatform::Netflix),
        ("vimeo", MediaPlatform::Vimeo),
    ]
    .into_iter()
    .find(|(tok, _)| matches_meta_token(&t, &a, &al, tok))
    .map_or(MediaPlatform::Unknown, |(_, plat)| plat)
}

fn is_youtube_music_caption(lower: &str) -> bool {
    [" | youtube music", " - youtube music", " – youtube music"]
        .iter()
        .any(|marker| {
            lower.rsplit_once(*marker).is_some_and(|(_, suffix)| {
                suffix.is_empty() || suffix.starts_with(" - ") || suffix.starts_with(" – ")
            })
        })
}

fn detect_primary_meta_platform(t: &str, a: &str, al: &str) -> Option<MediaPlatform> {
    if is_youtube_music_caption(t)
        || [t, a, al].iter().any(|field| {
            *field == "youtube music"
                || (field.contains("music.youtube.com") && is_youtube_music_url(field))
        })
    {
        return Some(MediaPlatform::YouTubeMusic);
    }
    if matches_meta_token(t, a, al, "youtube")
        || t.ends_with("- youtube")
        || t.ends_with("\u{2013} youtube")
    {
        return Some(MediaPlatform::YouTube);
    }
    if matches_meta_token(t, a, al, "twitch")
        || t.ends_with("- twitch")
        || t.ends_with("\u{2013} twitch")
    {
        return Some(MediaPlatform::Twitch);
    }
    if matches_meta_token(t, a, al, "apple music") || al.contains("music.apple.com") {
        return Some(MediaPlatform::AppleMusic);
    }
    (a.contains("bilibili")
        || t.contains("bilibili")
        || a.contains("哔哩哔哩")
        || t.contains("哔哩哔哩"))
    .then_some(MediaPlatform::Bilibili)
}

fn matches_meta_token(title: &str, artist: &str, album: &str, token: &str) -> bool {
    if artist.contains(token) || album.contains(token) {
        return true;
    }
    if token == "soundcloud" {
        return title == token
            || title.ends_with("- soundcloud")
            || title.ends_with("\u{2013} soundcloud")
            || title.contains("on soundcloud")
            || title.contains("| soundcloud");
    }
    title.contains(token)
}

const FALLBACK_WINDOW_TABLE: [(&str, MediaPlatform); 6] = [
    ("soundcloud", MediaPlatform::SoundCloud),
    ("deezer", MediaPlatform::Deezer),
    ("bandcamp", MediaPlatform::Bandcamp),
    ("netflix", MediaPlatform::Netflix),
    ("bilibili", MediaPlatform::Bilibili),
    ("vimeo", MediaPlatform::Vimeo),
];

fn match_fallback_platform_lower(s: &str) -> MediaPlatform {
    if (s.contains("discord") || s.contains("vesktop"))
        && !s.starts_with("discord -")
        && s != "discord"
        && s != "vesktop"
    {
        return MediaPlatform::Discord;
    }
    if s.contains("apple music") || s.contains("music.apple.com") {
        return MediaPlatform::AppleMusic;
    }
    if s.contains("tidal")
        && (s.contains("listen.tidal.com")
            || s.contains(" - tidal")
            || s.contains(" \u{2013} tidal"))
    {
        return MediaPlatform::Tidal;
    }
    if s.contains("哔哩哔哩") {
        return MediaPlatform::Bilibili;
    }
    if let Some((_, plat)) = FALLBACK_WINDOW_TABLE.iter().find(|(k, _)| s.contains(k)) {
        return *plat;
    }
    if s.contains("instagram") && (s.contains("reel") || s.contains("video")) {
        return MediaPlatform::Instagram;
    }
    if (s.contains("twitter") || s.contains(" / x")) && (s.contains("video") || s.contains("watch"))
    {
        return MediaPlatform::Twitter;
    }
    MediaPlatform::Unknown
}

/// Strips notification count badges, play/pause icons, timestamps, and browser/platform suffixes from window titles.
#[must_use]
pub fn extract_title_from_window(window_title: &str, platform_fallback: &str) -> String {
    let mut t = strip_leading_notification_count(window_title);
    t = t.trim_start_matches(|c: char| {
        c == '\u{25B6}' || c == '\u{23F8}' || c == '\u{FE0F}' || c.is_whitespace()
    });

    let after_prefix = t.trim_start_matches(|c: char| {
        c == '\u{25B6}' || c == '\u{23F8}' || c.is_whitespace() || c.is_ascii_digit() || c == ':'
    });
    if after_prefix.len() < t.len() && after_prefix.starts_with('|') {
        t = &after_prefix[1..];
    }
    let mut trimmed = t.trim();

    for sep in TITLE_SEPARATORS.iter().chain(MORE_TITLE_SEPARATORS.iter()) {
        if let Some(pos) = find_icase(trimmed, sep)
            && pos > 0
        {
            trimmed = &trimmed[..pos];
        }
    }

    trimmed = trimmed.trim();
    if let Some(last) = trimmed.chars().next_back()
        && matches!(last, '-' | '|' | '\u{2013}' | '\u{2022}')
    {
        let before_last = &trimmed[..trimmed.len() - last.len_utf8()];
        let without_ws = before_last.trim_end();
        if without_ws.len() < before_last.len() {
            trimmed = without_ws;
        }
    }

    if trimmed.is_empty() {
        platform_fallback.to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn strip_leading_notification_count(s: &str) -> &str {
    let Some(rest) = s.strip_prefix('(') else {
        return s;
    };
    let mut digit_end = 0usize;
    for (idx, ch) in rest.char_indices() {
        if ch.is_ascii_digit() {
            digit_end = idx + 1;
        } else {
            break;
        }
    }
    if digit_end == 0 {
        return s;
    }
    let after_digits = &rest[digit_end..];
    let after_plus = after_digits.strip_prefix('+').unwrap_or(after_digits);
    let Some(after_paren) = after_plus.strip_prefix(')') else {
        return s;
    };
    after_paren.trim_start()
}

const JUNK_TITLES: [&str; 17] = [
    "spotify",
    "advertisement",
    "windows media player",
    "spotify free",
    "spotify premium",
    "chrome",
    "edge",
    "brave",
    "opera",
    "firefox",
    "discord",
    "vesktop",
    "twitch",
    "netflix",
    "tidal",
    "deezer",
    "bandcamp",
];

const PIP_KEYWORDS: [&str; 21] = [
    "picture in picture",
    "picture-in-picture",
    "hình trong hình",
    "hinh trong hinh",
    "bild-in-bild",
    "image dans l'image",
    "pantalla en pantalla",
    "cuadro en cuadro",
    "画中画",
    "畫中畫",
    "子母画面",
    "子母畫面",
    "ピクチャー イン ピクチャー",
    "ピクチャーインピクチャー",
    "картинка в картинке",
    "imagem na imagem",
    "imagem sobre imagem",
    "finestra mobile",
    "gambar dalam gambar",
    "resim içinde resim",
    "화면 속 화면",
];

const PLATFORM_TITLE_KEYWORDS: [&str; 44] = [
    "spotify",
    "youtube",
    "soundcloud",
    "instagram",
    "twitter",
    " / x",
    "apple music",
    "apple",
    "music",
    "twitch",
    "discord",
    "vesktop",
    "netflix",
    "tidal",
    "deezer",
    "bandcamp",
    "bilibili",
    "哔哩哔哩",
    "vimeo",
    "crunchyroll",
    "prime video",
    "disney",
    "picture in picture",
    "picture-in-picture",
    "hình trong hình",
    "hinh trong hinh",
    "bild-in-bild",
    "image dans l'image",
    "pantalla en pantalla",
    "cuadro en cuadro",
    "画中画",
    "畫中畫",
    "子母画面",
    "子母畫面",
    "ピクチャー イン ピクチャー",
    "ピクチャーインピクチャー",
    "картинка в картинке",
    "pip",
    "imagem na imagem",
    "imagem sobre imagem",
    "finestra mobile",
    "gambar dalam gambar",
    "resim içinde resim",
    "화면 속 화면",
];

const URL_PATTERNS: [&str; 16] = [
    "http://",
    "https://",
    "youtube.com/",
    "youtu.be/",
    "twitch.tv/",
    "discord.com/",
    "soundcloud.com/",
    "open.spotify.com/",
    "music.apple.com/",
    "tidal.com/",
    "deezer.com/",
    "bandcamp.com/",
    "netflix.com/",
    "bilibili.com/",
    "vimeo.com/",
    "crunchyroll.com/",
];

const MEDIA_URL_PATTERNS: [&str; 16] = [
    "youtube.com/watch",
    "youtu.be/",
    "music.youtube.com/watch",
    "twitch.tv/",
    "discord.com/channels/",
    "discord.com/app",
    "soundcloud.com/",
    "open.spotify.com/",
    "music.apple.com/",
    "listen.tidal.com/",
    "deezer.com/",
    "bandcamp.com/",
    "netflix.com/watch",
    "bilibili.com/video",
    "vimeo.com/",
    "crunchyroll.com/watch",
];

/// Parses an extracted `SoundCloud` window caption into `(artist, track)`.
#[must_use]
pub fn parse_soundcloud_title(extracted: &str) -> (String, String) {
    if extracted.trim().is_empty() {
        return ("SoundCloud".to_owned(), "SoundCloud".to_owned());
    }
    let mut cleaned = extracted.trim();
    if cleaned.len() > 7 && cleaned.as_bytes()[..7].eq_ignore_ascii_case(b"Stream ") {
        cleaned = cleaned[7..].trim();
    }
    let mut by_artist = None;
    if let Some((left, right)) = split_soundcloud_by(cleaned) {
        if let Some(pair) = check_soundcloud_by_dash(cleaned, left, right) {
            return pair;
        }
        cleaned = left;
        by_artist = Some(right);
    }
    if let Some(pair) = split_soundcloud_dash(cleaned) {
        return pair;
    }
    if let Some(artist) = by_artist.filter(|a| !a.is_empty()) {
        return (artist.to_owned(), cleaned.to_owned());
    }
    ("SoundCloud".to_owned(), cleaned.to_owned())
}

fn split_soundcloud_by(cleaned: &str) -> Option<(&str, &str)> {
    let by_idx = rfind_ascii_icase(cleaned, " by ")?;
    if by_idx == 0 || by_idx + 4 >= cleaned.len() {
        return None;
    }
    let cand_track = cleaned[..by_idx].trim();
    let cand_artist = cleaned[by_idx + 4..].trim();
    if cand_track.is_empty() || cand_artist.is_empty() {
        None
    } else {
        Some((cand_track, cand_artist))
    }
}

fn check_soundcloud_by_dash(
    cleaned: &str,
    cand_track: &str,
    cand_artist: &str,
) -> Option<(String, String)> {
    let ends_dash = cand_track.ends_with(" -")
        || cand_track.ends_with(" \u{2013}")
        || cand_track.ends_with(" \u{2014}");
    if !ends_dash {
        return None;
    }
    let last_len = cand_track.chars().next_back().map_or(0, char::len_utf8);
    let track = cand_track[..cand_track.len() - last_len].trim_end();
    if track.is_empty() || cand_artist.is_empty() {
        return None;
    }
    let by_idx = rfind_ascii_icase(cleaned, " by ")?;
    let disp_artist = cleaned[by_idx + 1..].trim();
    Some((disp_artist.to_owned(), track.to_owned()))
}

fn split_soundcloud_dash(cleaned: &str) -> Option<(String, String)> {
    for sep in [" - ", " \u{2013} ", " \u{2014} "] {
        if let Some(sep_idx) = cleaned.find(sep)
            && sep_idx > 0
            && sep_idx + sep.len() < cleaned.len()
        {
            let dash_artist = cleaned[..sep_idx].trim();
            let dash_track = cleaned[sep_idx + sep.len()..].trim();
            if !dash_artist.is_empty() && !dash_track.is_empty() {
                return Some((dash_artist.to_owned(), dash_track.to_owned()));
            }
        }
    }
    None
}

fn rfind_ascii_icase(haystack: &str, needle: &str) -> Option<usize> {
    if needle.is_empty() {
        return Some(haystack.len());
    }
    let hb = haystack.as_bytes();
    let nb = needle.as_bytes();
    if nb.len() > hb.len() {
        return None;
    }
    (0..=(hb.len() - nb.len()))
        .rev()
        .find(|&i| haystack.is_char_boundary(i) && hb[i..i + nb.len()].eq_ignore_ascii_case(nb))
}

/// Returns `true` when `title` is a generic player placeholder or advertisement caption.
#[must_use]
pub fn is_junk_title(title: &str, artist: &str) -> bool {
    if title.is_empty() {
        return true;
    }
    let lower_title = title.to_lowercase();
    if JUNK_TITLES.contains(&lower_title.as_str()) {
        return true;
    }
    lower_title == "youtube" && (artist.is_empty() || artist.to_lowercase() == "youtube")
}

/// Returns `true` if `title` denotes a Picture-in-Picture browser window (`PipDetector.IsPipTitle`).
#[must_use]
pub fn is_pip_title(title: &str) -> bool {
    let trimmed = title.trim();
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_lowercase();
    if PIP_KEYWORDS.iter().any(|kw| lower.contains(kw)) {
        return true;
    }
    lower == "pip"
        || has_edge_label(&lower, "(pip)")
        || has_edge_label(&lower, "[pip]")
        || lower.ends_with(" - pip")
}

fn has_edge_label(title_lower: &str, label: &str) -> bool {
    if title_lower == label {
        return true;
    }
    if title_lower.len() <= label.len() {
        return false;
    }
    if let Some(after) = title_lower.strip_prefix(label)
        && after.chars().next().is_some_and(char::is_whitespace)
    {
        return true;
    }
    if let Some(before) = title_lower.strip_suffix(label)
        && before.chars().next_back().is_some_and(char::is_whitespace)
    {
        return true;
    }
    false
}

/// Returns `true` if `title` contains a known streaming platform or `PiP` caption (`WindowTitleScanner`).
#[must_use]
pub fn matches_platform_title(title: &str) -> bool {
    if title.is_empty() {
        return false;
    }
    if title.contains(" \u{2022} ")
        && let Some(sep) = title.rfind(['-', '\u{2014}'])
        && is_browser_app(&title[sep + title[sep..].chars().next().map_or(1, char::len_utf8)..])
    {
        return true;
    }
    PLATFORM_TITLE_KEYWORDS
        .iter()
        .any(|kw| contains_icase(title, kw))
}

/// Returns `true` if `val` looks like a browser address-bar URL (`WindowTitleScanner.IsAddressBarValue`).
#[must_use]
pub fn is_address_bar_value(val: &str) -> bool {
    if val.is_empty() {
        return false;
    }
    contains_icase(val, "youtube.com/watch")
        || contains_icase(val, "youtu.be/")
        || contains_icase(val, "soundcloud.com/")
        || val
            .get(..7)
            .is_some_and(|p| p.eq_ignore_ascii_case("http://"))
        || val
            .get(..8)
            .is_some_and(|p| p.eq_ignore_ascii_case("https://"))
        || contains_icase(val, ".com/")
        || contains_icase(val, ".org/")
}

/// Returns `true` if `s` looks like a supported media URL or web origin.
#[must_use]
pub fn looks_like_url(s: &str) -> bool {
    !s.trim().is_empty() && URL_PATTERNS.iter().any(|p| contains_icase(s, p))
}

/// Normalizes a browser URL string, prepending `https://` when scheme is omitted.
#[must_use]
pub fn normalize_url(s: &str) -> String {
    let trimmed = s.trim();
    if trimmed.contains('.')
        && !trimmed
            .get(..4)
            .is_some_and(|p| p.eq_ignore_ascii_case("http"))
    {
        format!("https://{trimmed}")
    } else {
        trimmed.to_owned()
    }
}

/// Returns `true` if `url` points to a direct media playback page.
#[must_use]
pub fn is_media_url(url: &str) -> bool {
    !url.is_empty() && MEDIA_URL_PATTERNS.iter().any(|p| contains_icase(url, p))
}

/// Splits a Spotify Desktop window caption `"Artist - Track"` into `(artist, track)`.
#[must_use]
pub fn parse_spotify_window_title(window_title: &str) -> Option<(String, String)> {
    let trimmed = window_title.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("spotify")
        || trimmed.eq_ignore_ascii_case("spotify free")
        || trimmed.eq_ignore_ascii_case("spotify premium")
        || trimmed.eq_ignore_ascii_case("advertisement")
    {
        return None;
    }
    let (artist, track) = trimmed.split_once(" - ")?;
    let a = artist.trim();
    let t = track.trim();
    if a.is_empty() || t.is_empty() {
        return None;
    }
    Some((a.to_owned(), t.to_owned()))
}

/// SMTC exposes the clip length without a preview flag.
#[must_use]
pub fn is_tidal_preview_duration(duration_ticks: i64) -> bool {
    use super::progress::TICKS_PER_SECOND;
    [30, 60].into_iter().any(|seconds| {
        duration_ticks.abs_diff(seconds * TICKS_PER_SECOND) <= TICKS_PER_SECOND.unsigned_abs()
    })
}

/// TIDAL Web can show the artist or album page while SMTC reports the playing song.
#[must_use]
pub fn matches_tidal_page(window_title: &str, artist: &str, album: &str) -> bool {
    let lower = window_title.to_lowercase();
    let Some((_, suffix)) = lower
        .rsplit_once(" - tidal")
        .or_else(|| lower.rsplit_once(" – tidal"))
    else {
        return false;
    };
    if !suffix.is_empty() && !suffix.starts_with(" - ") && !suffix.starts_with(" – ") {
        return false;
    }
    let page = extract_title_from_window(window_title, "");
    if page.is_empty() {
        return false;
    }
    if page.eq_ignore_ascii_case(album.trim()) {
        return true;
    }
    let name = normalize_for_loose_match(&page);
    !name.is_empty()
        && (name == normalize_for_loose_match(artist)
            || name == normalize_for_loose_match(clean_artist_span(artist)))
}

/// Parameters for [`detect_from_window_title`].
#[derive(Debug, Clone, Copy)]
pub struct WindowTitleDetectInput<'a> {
    /// Browser window caption.
    pub win_title: &'a str,
    /// Lowercased current track title.
    pub track_lower: &'a str,
    /// Loosely normalized current track title.
    pub track_norm: &'a str,
    /// Whether an active SMTC track title is present.
    pub has_track: bool,
    /// Raw current track title.
    pub cur_track: &'a str,
}

/// Refines platform and optional improved track title from a visible browser window caption.
#[must_use]
pub fn detect_from_window_title(
    input: &WindowTitleDetectInput<'_>,
) -> Option<(MediaPlatform, Option<String>)> {
    let win_lower = input.win_title.to_lowercase();
    let mut track_match = win_lower.contains(input.track_lower);
    if !track_match && !input.track_norm.is_empty() {
        track_match = normalize_for_loose_match(&win_lower).contains(input.track_norm);
    }
    if input.has_track && !track_match {
        return None;
    }
    let (detected, primary_key) = classify_window_platform_lower(&win_lower);
    if detected == MediaPlatform::Unknown {
        return None;
    }
    let better_track = primary_key.and_then(|key| {
        let extracted = extract_title_from_window(input.win_title, key);
        if extracted.trim().is_empty() {
            return None;
        }
        let is_better = input.cur_track.is_empty()
            || (extracted.encode_utf16().count() > input.cur_track.encode_utf16().count()
                && normalize_for_loose_match(&extracted)
                    .contains(&normalize_for_loose_match(input.cur_track)));
        is_better.then_some(extracted)
    });
    Some((detected, better_track))
}

fn classify_window_platform_lower(win_lower: &str) -> (MediaPlatform, Option<&'static str>) {
    // The web player adds localized guest credits to the caption. SMTC has the song title.
    if is_youtube_music_caption(win_lower) || is_youtube_music_url(win_lower) {
        return (MediaPlatform::YouTubeMusic, None);
    }
    if win_lower.contains("youtube")
        && !win_lower.starts_with("youtube -")
        && win_lower != "youtube"
    {
        (MediaPlatform::YouTube, Some("YouTube"))
    } else if win_lower.contains("twitch")
        && !win_lower.starts_with("twitch -")
        && win_lower != "twitch"
    {
        (MediaPlatform::Twitch, Some("Twitch"))
    } else if (win_lower.contains("discord") || win_lower.contains("vesktop"))
        && !win_lower.starts_with("discord -")
        && win_lower != "discord"
        && win_lower != "vesktop"
    {
        (MediaPlatform::Discord, Some("Discord"))
    } else {
        let mut fb = match_fallback_platform_lower(win_lower);
        if fb == MediaPlatform::Unknown
            && win_lower.contains("apple")
            && win_lower.contains("music")
        {
            fb = MediaPlatform::AppleMusic;
        }
        (fb, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn youtube_music_is_distinct_from_youtube_video() {
        let music = MediaPlatform::YouTubeMusic;
        assert_eq!(MediaPlatform::from_raw(music as i32), music);
        assert_eq!(MediaPlatform::parse(music.to_display_string()), music);
        assert!(music.uses_web_timeline());
        for app in [
            "YouTube Music.exe",
            "YouTubeMusic",
            "com.github.th-ch.youtube-music",
        ] {
            assert_eq!(classify_app_id(app).platform, music);
            assert_eq!(detect_from_app_id(app), music);
        }
        assert_eq!(
            detect_platform_from_metadata(
                "Song",
                "Artist",
                "https://music.youtube.com/watch?v=abcdefghijk"
            ),
            music
        );
        assert_eq!(
            detect_platform_from_metadata("Song", "Artist", "YouTube"),
            MediaPlatform::YouTube
        );
        assert_eq!(
            classify_window_platform_lower("song - youtube music - chrome").0,
            music
        );
        assert_eq!(
            classify_window_platform_lower("youtube music review - youtube").0,
            MediaPlatform::YouTube
        );
    }

    #[test]
    fn platform_classification_and_title_extraction_match_expected() {
        assert_eq!(detect_from_app_id("Spotify.exe"), MediaPlatform::Spotify);
        assert_eq!(detect_from_app_id("DiscordPTB.exe"), MediaPlatform::Discord);
        assert!(is_browser_app("msedge.exe"));
        assert!(!is_browser_app("Spotify.exe"));

        let extracted = extract_title_from_window(
            "Stream Midnight City by M83 | Listen online for free on SoundCloud - Google Chrome",
            "SoundCloud",
        );
        assert_eq!(extracted, "Stream Midnight City by M83");
        assert_eq!(
            parse_soundcloud_title(&extracted),
            ("M83".to_owned(), "Midnight City".to_owned())
        );

        assert!(is_pip_title("Picture-in-Picture"));
        assert!(is_known_browser_process("msedge"));
        assert!(matches_platform_title("Song - YouTube - Chrome"));
    }

    #[test]
    fn browser_progress_source_and_logical_session_helpers_cover_modern_browsers() {
        assert!(is_browser_progress_source(
            MediaPlatform::Unknown,
            false,
            "Helium.exe"
        ));
        assert!(is_browser_progress_source(
            MediaPlatform::Bilibili,
            false,
            "app"
        ));
        assert!(!is_browser_progress_source(
            MediaPlatform::Spotify,
            false,
            "Spotify.exe"
        ));
        assert!(!has_logical_session_changed("", "", "chrome", "c|1"));
        assert!(has_logical_session_changed(
            "chrome", "c|1", "chrome", "c|2"
        ));
        assert!(!has_logical_session_changed(
            "chrome", "c|1", "chrome", "c|1"
        ));
    }
}
