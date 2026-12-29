//! On-demand `SoundCloud` / `YouTube` HTTPS artwork URL resolution when browser SMTC omits cover art.

use std::time::Duration;

use reqwest::{Client, Url};
use serde::Deserialize;
use vnotch_core::foundation::catalog::{CatalogKind, CatalogQuery, catalog_select};
use vnotch_core::lyrics::LyricsLookupMeta;
use vnotch_core::media::heuristics::is_likely_soundcloud_placeholder_url;
use vnotch_core::media::platform::MediaPlatform;
use vnotch_core::media::soundcloud::{
    SoundcloudCandidate, extract_track_url, extract_track_urls_from_search_html, is_oembed_match,
    is_trusted_artwork_url, sanitize_search_text, upgrade_artwork_url_high_res,
};
use vnotch_core::media::youtube::{
    YoutubeParseKind, extract_youtube_video_id_with_mode, is_valid_video_id,
    parse_youtube_payload_with_expected,
};

use super::lyrics_upstreams::search_ytm_video_id;
use super::window_scan::{find_browser_url, find_youtube_link, matches_source_process};

use super::http_shared::{MAX_TEXT_RESPONSE_BYTES, http_client, read_limited_bytes, runtime};
use super::uia_winevent::StaUiaWorker;

const OEMBED_TIMEOUT: Duration = Duration::from_millis(2500);

/// Request JSON accepted by `vn_media_engine_resolve_artwork_url`.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct ArtworkResolveRequest {
    pub track: String,
    pub artist: String,
    pub album: String,
    pub duration_ms: i64,
    pub youtube_video_id: String,
    pub source_app_id: String,
    pub media_source: String,
    pub browser_lookup_done: bool,
    pub enable_youtube_api: bool,
    pub youtube_api_key: String,
}

impl ArtworkResolveRequest {
    fn search_key(&self) -> Option<&str> {
        let key = self.youtube_api_key.trim();
        (self.enable_youtube_api
            && !key.is_empty()
            && MediaPlatform::parse(&self.media_source).is_youtube())
        .then_some(key)
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct SoundCloudOembedDto {
    title: String,
    author_name: String,
    thumbnail_url: String,
}

pub(crate) fn resolve_fallback_url_blocking(
    uia: &StaUiaWorker,
    inspect_browser_urls: bool,
    req: &ArtworkResolveRequest,
) -> String {
    let title = req.track.trim();
    if title.is_empty() {
        return String::new();
    }
    let platform = MediaPlatform::parse(&req.media_source);
    if platform == MediaPlatform::Spotify {
        return resolve_online_artwork(req, platform, title, &[]);
    }
    if platform != MediaPlatform::SoundCloud
        && let Some(id) = extract_youtube_video_id_with_mode(&req.youtube_video_id, 2)
    {
        return thumbnail_url(&id);
    }
    let mut windows = Vec::new();
    if inspect_browser_urls && !req.browser_lookup_done {
        windows = uia.scan_visible_windows();
        windows.retain(|w| matches_source_process(&req.source_app_id, &w.process_name));
    }
    if (platform.is_youtube()
        || matches!(platform, MediaPlatform::Browser | MediaPlatform::Unknown))
        && let Some((id, _)) = find_youtube_link(&windows, title, &req.artist, platform)
    {
        return thumbnail_url(&id);
    }
    resolve_online_artwork(req, platform, title, &windows)
}

fn resolve_online_artwork(
    req: &ArtworkResolveRequest,
    platform: MediaPlatform,
    title: &str,
    windows: &[super::VisibleWindowInfo],
) -> String {
    let Ok(rt) = runtime() else {
        return String::new();
    };
    let Ok(client) = http_client() else {
        return String::new();
    };
    if platform == MediaPlatform::Spotify {
        let artwork = rt.block_on(resolve_spotify_artwork(client, title, req));
        return artwork.unwrap_or_default();
    }
    if platform == MediaPlatform::YouTubeMusic && !req.artist.trim().is_empty() {
        let meta = LyricsLookupMeta {
            title,
            artist: req.artist.trim(),
            duration_secs: 0,
        };
        if let Some(id) = rt.block_on(search_ytm_video_id(client, meta)) {
            return thumbnail_url(&id);
        }
    }
    if platform.is_youtube() {
        return req
            .search_key()
            .and_then(|key| rt.block_on(search_youtube(client, title, &req.artist, key)))
            .map_or_else(String::new, |id| thumbnail_url(&id));
    }
    let browser_sc = find_browser_url(windows, title, None, extract_track_url);
    let primary_artist = strip_playlist_artist_suffix(req.artist.trim());
    rt.block_on(resolve_soundcloud_artwork(
        client,
        title,
        primary_artist,
        browser_sc.as_deref(),
    ))
    .unwrap_or_default()
}

async fn resolve_spotify_artwork(
    client: &Client,
    title: &str,
    req: &ArtworkResolveRequest,
) -> Option<String> {
    let artist = req.artist.trim();
    if artist.is_empty() {
        return None;
    }
    let bytes = tokio::time::timeout(
        OEMBED_TIMEOUT,
        super::spotify_canvas::find_artwork_tracks(client, title, artist),
    )
    .await
    .ok()??;
    spotify_cover(&bytes, req)
}

fn spotify_cover(bytes: &[u8], req: &ArtworkResolveRequest) -> Option<String> {
    let query = CatalogQuery {
        title: req.track.trim(),
        artist: req.artist.trim(),
        album: &req.album,
        target_ms: req.duration_ms,
        ..Default::default()
    };
    let art = catalog_select(bytes, CatalogKind::SpotifyPathfinderDisplay, &query)
        .ok()?
        .key;
    let url = Url::parse(&art).ok()?;
    (url.scheme() == "https" && url.host_str()? == "i.scdn.co" && url.path().starts_with("/image/"))
        .then_some(art)
}

fn thumbnail_url(id: &str) -> String {
    format!("https://i.ytimg.com/vi/{id}/hqdefault.jpg")
}

fn strip_playlist_artist_suffix(artist: &str) -> &str {
    artist
        .split_once(" in ")
        .map_or(artist, |(uploader, _)| uploader.trim())
}

async fn search_youtube(client: &Client, title: &str, artist: &str, key: &str) -> Option<String> {
    let query = format!("{title} {artist}");
    let url = Url::parse_with_params(
        "https://youtube.googleapis.com/youtube/v3/search",
        &[
            ("part", "snippet"),
            ("type", "video"),
            ("maxResults", "5"),
            ("q", query.trim()),
        ],
    )
    .ok()?;
    let response = client
        .get(url)
        .header("x-goog-api-key", key)
        .timeout(OEMBED_TIMEOUT)
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let bytes = read_limited_bytes(response, MAX_TEXT_RESPONSE_BYTES).await?;
    matching_video_id(std::str::from_utf8(&bytes).ok()?, title)
}

fn matching_video_id(response: &str, title: &str) -> Option<String> {
    parse_youtube_payload_with_expected(YoutubeParseKind::DataApiSearch, response, title)
        .ok()?
        .videos
        .into_iter()
        .map(|video| video.video_id)
        .find(|id| is_valid_video_id(id))
}

async fn resolve_soundcloud_artwork(
    client: &Client,
    title: &str,
    artist: &str,
    direct_track_url: Option<&str>,
) -> Option<String> {
    if let Some(url) = direct_track_url
        && let Some(art) = fetch_matching_oembed(client, url, (title, artist)).await
    {
        return Some(art);
    }
    let clean_title = sanitize_search_text(title);
    let query = if artist.is_empty() {
        clean_title
    } else {
        format!("{clean_title} {artist}")
    };
    let search_url = Url::parse_with_params(
        "https://soundcloud.com/search/sounds",
        &[("q", query.as_str())],
    )
    .ok()?;
    let html = fetch_utf8(client, search_url).await?;
    for candidate_url in extract_track_urls_from_search_html(&html, 3) {
        if let Some(art) = fetch_matching_oembed(client, &candidate_url, (title, artist)).await {
            return Some(art);
        }
    }
    None
}

async fn fetch_matching_oembed(
    client: &Client,
    track_url: &str,
    (target_title, target_artist): (&str, &str),
) -> Option<String> {
    let oembed_url = Url::parse_with_params(
        "https://soundcloud.com/oembed",
        &[("format", "json"), ("url", track_url)],
    )
    .ok()?;
    let body = fetch_utf8(client, oembed_url).await?;
    let dto: SoundCloudOembedDto = serde_json::from_str(&body).ok()?;
    let matched = is_oembed_match(SoundcloudCandidate {
        target_title,
        target_artist,
        candidate_title: &dto.title,
        candidate_author: &dto.author_name,
    });
    if !matched {
        return None;
    }
    let upgraded = upgrade_artwork_url_high_res(&dto.thumbnail_url);
    (is_trusted_artwork_url(&upgraded) && !is_likely_soundcloud_placeholder_url(&upgraded))
        .then_some(upgraded)
}

async fn fetch_utf8(client: &Client, url: Url) -> Option<String> {
    let resp = client.get(url).timeout(OEMBED_TIMEOUT).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let bytes = read_limited_bytes(resp, MAX_TEXT_RESPONSE_BYTES).await?;
    String::from_utf8(bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spotify_selects_matching_album_art() {
        let req = ArtworkResolveRequest {
            track: "Summer song".into(),
            artist: "Singer".into(),
            duration_ms: 180_000,
            ..Default::default()
        };
        let bytes = br#"{"data":{"searchV2":{"tracksV2":{"items":[{"item":{"data":{
            "name":"Summer song","artists":{"items":[{"profile":{"name":"Singer"}}]},
            "albumOfTrack":{"coverArt":{"sources":[
                {"width":64,"url":"https://i.scdn.co/image/small"},
                {"width":640,"url":"https://i.scdn.co/image/large"}
            ]}}
        }}}]}}}}"#;
        assert_eq!(
            spotify_cover(bytes, &req).as_deref(),
            Some("https://i.scdn.co/image/large")
        );
        let other = ArtworkResolveRequest {
            artist: "Someone else".into(),
            ..req
        };
        assert!(spotify_cover(bytes, &other).is_none());
    }

    #[test]
    fn youtube_lookup_requires_config_and_matching_video() {
        let mut req = ArtworkResolveRequest {
            track: "Summer song".into(),
            media_source: "YouTube".into(),
            ..Default::default()
        };
        assert!(req.search_key().is_none());
        req.youtube_api_key = "fixture".into();
        assert!(req.search_key().is_none());
        req.enable_youtube_api = true;
        assert_eq!(req.search_key(), Some("fixture"));
        req.media_source = "YouTube Music".into();
        assert_eq!(req.search_key(), Some("fixture"));
        req.media_source = "SoundCloud".into();
        assert!(req.search_key().is_none());
        let response = r#"{"items":[{"id":{"videoId":"abcdefghijk"},"snippet":{"title":"Other"}},
            {"id":{"videoId":"dQw4w9WgXcQ"},"snippet":{"title":"Summer song"}}]}"#;
        assert_eq!(
            matching_video_id(response, "Summer song").as_deref(),
            Some("dQw4w9WgXcQ")
        );
        assert!(matching_video_id(response, "Different").is_none());
    }
}
