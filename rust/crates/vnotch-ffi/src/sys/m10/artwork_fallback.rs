//! On-demand `SoundCloud` / `YouTube` HTTPS artwork URL resolution when browser SMTC omits cover art.

use std::time::Duration;

use reqwest::{Client, Url};
use serde::Deserialize;
use vnotch_core::media::heuristics::is_likely_soundcloud_placeholder_url;
use vnotch_core::media::soundcloud::{
    SoundcloudCandidate, extract_track_url, extract_track_urls_from_search_html, is_oembed_match,
    sanitize_search_text, upgrade_artwork_url_high_res,
};
use vnotch_core::media::youtube::extract_youtube_video_id_with_mode;

use super::http_shared::{MAX_TEXT_RESPONSE_BYTES, http_client, read_limited_bytes, runtime};
use super::uia_winevent::StaUiaWorker;

const OEMBED_TIMEOUT: Duration = Duration::from_millis(2500);

/// Request JSON accepted by `vn_media_engine_resolve_artwork_url`.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct ArtworkResolveRequest {
    pub track: String,
    pub artist: String,
    pub youtube_video_id: String,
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
    if let Some(yt_id) = non_empty_yt_id(&req.youtube_video_id) {
        return format!("https://i.ytimg.com/vi/{yt_id}/hqdefault.jpg");
    }
    let (browser_yt, browser_sc) = if inspect_browser_urls {
        scan_browser_media_urls(uia)
    } else {
        (None, None)
    };
    if let Some(yt_id) = browser_yt {
        return format!("https://i.ytimg.com/vi/{yt_id}/hqdefault.jpg");
    }
    let Ok(rt) = runtime() else {
        return String::new();
    };
    let Ok(client) = http_client() else {
        return String::new();
    };
    let primary_artist = strip_playlist_artist_suffix(req.artist.trim());
    rt.block_on(resolve_soundcloud_artwork(
        client,
        title,
        primary_artist,
        browser_sc.as_deref(),
    ))
    .unwrap_or_default()
}

fn non_empty_yt_id(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.len() == 11 {
        return Some(trimmed.to_owned());
    }
    extract_youtube_video_id_with_mode(trimmed, 2)
}

fn strip_playlist_artist_suffix(artist: &str) -> &str {
    artist
        .split_once(" in ")
        .map_or(artist, |(uploader, _)| uploader.trim())
}

#[cfg(all(windows, not(miri)))]
fn scan_browser_media_urls(uia: &StaUiaWorker) -> (Option<String>, Option<String>) {
    let windows = uia.scan_visible_windows();
    let mut sc_found = None;
    for w in &windows {
        let firefox = w.process_name.eq_ignore_ascii_case("firefox");
        let Some(res) = super::window_scan::scan_browser_chrome(w.hwnd, firefox) else {
            continue;
        };
        if let Some(id) = extract_youtube_video_id_with_mode(&res.url, 2)
            .or_else(|| extract_youtube_video_id_with_mode(&res.address, 2))
        {
            return (Some(id), None);
        }
        if sc_found.is_none() {
            sc_found = extract_track_url(&res.url).or_else(|| extract_track_url(&res.address));
        }
        for tab in &res.tabs {
            if let Some(id) = extract_youtube_video_id_with_mode(&tab.url, 2) {
                return (Some(id), None);
            }
            if sc_found.is_none() {
                sc_found = extract_track_url(&tab.url);
            }
        }
    }
    (None, sc_found)
}

#[cfg(not(all(windows, not(miri))))]
fn scan_browser_media_urls(_uia: &StaUiaWorker) -> (Option<String>, Option<String>) {
    (None, None)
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
    (!upgraded.is_empty() && !is_likely_soundcloud_placeholder_url(&upgraded)).then_some(upgraded)
}

async fn fetch_utf8(client: &Client, url: Url) -> Option<String> {
    let resp = client.get(url).timeout(OEMBED_TIMEOUT).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let bytes = read_limited_bytes(resp, MAX_TEXT_RESPONSE_BYTES).await?;
    String::from_utf8(bytes).ok()
}
