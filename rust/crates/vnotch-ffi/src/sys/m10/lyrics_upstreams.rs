//! Async HTTP upstream clients for all 17 synced and fallback lyrics providers.

use std::sync::Arc;
use std::time::Duration;

use reqwest::{Client, StatusCode, Url};
use tokio::sync::OnceCell;
use vnotch_core::foundation::catalog::{CatalogKind, CatalogQuery, catalog_select};
use vnotch_core::foundation::catalog_match::lyrics_normalize_for_matching;
use vnotch_core::lyrics::{
    LyricFormatKind, LyricsLookupMeta, LyricsProvider, LyricsSyncTier, MusixmatchMacroResult,
    ParsedLyrics, ProviderPayloadResult, classify_sync_tier, decode_krc_to_utf8,
    extract_genius_lyrics_html, extract_genius_song_url, extract_megalobiz_href,
    extract_megalobiz_lrc, extract_ytm_lyrics_browse_id, extract_ytm_search_video_id,
    generate_search_candidates, lyrics_candidate_matches, lyrics_payload_matches, parse_lyrics,
    parse_musixmatch_macro_payload, parse_musixmatch_richsync_envelope, parse_simpmusic_payload,
    parse_structured_lyrics_payload, parse_ytm_browse_lyrics, select_catalog_track_id,
    strip_title_extras,
};
use vnotch_core::media::youtube::{YoutubeParseKind, parse_youtube_payload};

use super::http_shared::{
    MAX_TEXT_RESPONSE_BYTES, decode_base64, http_client, is_public_ip_addr, read_limited_bytes,
    track_lookup_url,
};
use super::lyrics_providers::{
    LyricsCacheEntry, LyricsFetchRequestJson, LyricsSessionHost, SubtitleConfigJson,
    fetch_youtube_subtitles,
};

const TIMEOUT_FAST: Duration = Duration::from_millis(2200);
const TIMEOUT_SCRAPE: Duration = Duration::from_millis(2700);
const BROWSER_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/128.0.0.0 Safari/537.36";

pub(crate) struct ProviderHit {
    pub(crate) tier: LyricsSyncTier,
    pub(crate) entry: LyricsCacheEntry,
}

pub(crate) enum ProviderOutcome {
    Hit(ProviderHit),
    Miss,
    Cooldown,
}

/// Per-request shared context coalescing common ID lookups (`YouTube` `videoId`) across parallel tasks.
pub(crate) struct SharedLookupContext {
    pub(crate) host: Arc<LyricsSessionHost>,
    pub(crate) req: LyricsFetchRequestJson,
    pub(crate) spotify_id: String,
    pub(crate) subtitle_cfg: SubtitleConfigJson,
    yt_video_id: OnceCell<Option<String>>,
}

impl SharedLookupContext {
    pub(crate) fn new(
        host: Arc<LyricsSessionHost>,
        req: LyricsFetchRequestJson,
        spotify_id: String,
        subtitle_cfg: SubtitleConfigJson,
    ) -> Self {
        Self {
            host,
            req,
            spotify_id,
            subtitle_cfg,
            yt_video_id: OnceCell::new(),
        }
    }

    pub(crate) fn meta(&self) -> LyricsLookupMeta<'_> {
        lookup_meta(&self.req)
    }

    pub(crate) async fn resolve_yt_video_id(&self, client: &Client) -> Option<String> {
        let explicit = self.req.youtube_video_id.trim();
        if !explicit.is_empty() {
            return Some(explicit.to_owned());
        }
        self.yt_video_id
            .get_or_init(|| search_ytm_video_id(client, self.meta()))
            .await
            .clone()
    }
}

pub(crate) async fn try_fetch_from_provider(
    provider_idx: u8,
    ctx: &SharedLookupContext,
) -> ProviderOutcome {
    let Ok(client) = http_client() else {
        return ProviderOutcome::Miss;
    };
    let Some(provider) = LyricsProvider::from_index(provider_idx) else {
        return ProviderOutcome::Miss;
    };
    dispatch_provider(provider, client, ctx).await
}

async fn dispatch_provider(
    provider: LyricsProvider,
    client: &Client,
    ctx: &SharedLookupContext,
) -> ProviderOutcome {
    match provider {
        LyricsProvider::BiniLyrics => fetch_binilyrics(client, &ctx.req).await,
        LyricsProvider::BetterLyrics | LyricsProvider::BetterLyricsPortato => {
            fetch_betterlyrics_variant(provider, client, ctx).await
        }
        LyricsProvider::PaxSenix => fetch_paxsenix_apple(client, ctx).await,
        LyricsProvider::PaxSenixSpotify => fetch_paxsenix_spotify(client, ctx).await,
        LyricsProvider::PaxSenixMusixmatch => fetch_paxsenix_musixmatch(client, &ctx.req).await,
        LyricsProvider::LyricsPlus => fetch_lyricsplus(client, &ctx.req).await,
        LyricsProvider::SimpMusic => fetch_simpmusic(client, ctx).await,
        LyricsProvider::Unison => fetch_unison(client, ctx).await,
        LyricsProvider::YouTubeCaptions => fetch_yt_captions_provider(client, ctx).await,
        LyricsProvider::YouTubeMusic => fetch_yt_music_provider(client, ctx).await,
        LyricsProvider::Megalobiz => fetch_megalobiz(client, ctx).await,
        LyricsProvider::KuGou => fetch_kugou(client, &ctx.req).await,
        LyricsProvider::Lrclib => fetch_lrclib_candidates(client, &ctx.req).await,
        LyricsProvider::Musixmatch => fetch_musixmatch_direct(client, ctx).await,
        LyricsProvider::Genius => fetch_genius(client, ctx).await,
        LyricsProvider::Qobuzify => fetch_qobuzify(client, ctx).await,
    }
}

async fn fetch_betterlyrics_variant(
    provider: LyricsProvider,
    client: &Client,
    ctx: &SharedLookupContext,
) -> ProviderOutcome {
    let (url, name) = if matches!(provider, LyricsProvider::BetterLyricsPortato) {
        (
            "https://lyrics-api.boidu.dev/qq/getLyrics",
            "BetterLyrics Portato",
        )
    } else {
        ("https://lyrics-api.boidu.dev/getLyrics", "BetterLyrics")
    };
    fetch_betterlyrics(client, ctx, url, name).await
}

fn should_cooldown_status(status: StatusCode) -> bool {
    status.is_server_error() || status == StatusCode::TOO_MANY_REQUESTS
}

fn is_safe_public_https(url: &Url) -> bool {
    if url.scheme() != "https" {
        return false;
    }
    let Some(host) = url.host_str() else {
        return false;
    };
    if host.eq_ignore_ascii_case("localhost") || !host.contains('.') {
        return false;
    }
    if let Ok(ip) = host.trim_matches(['[', ']']).parse() {
        return is_public_ip_addr(ip);
    }
    true
}

async fn get_https_bytes(
    client: &Client,
    mut url: Url,
    ua: Option<&str>,
    timeout: Duration,
) -> Result<Option<Vec<u8>>, ()> {
    for _ in 0..=3 {
        if !is_safe_public_https(&url) {
            return Ok(None);
        }
        let req = ua.map_or_else(
            || client.get(url.clone()),
            |a| client.get(url.clone()).header("User-Agent", a),
        );
        let Ok(resp) = req.timeout(timeout).send().await else {
            return Err(());
        };
        if should_cooldown_status(resp.status()) {
            return Err(());
        }
        if resp.status().is_redirection() {
            let Some(next) = resolve_redirect_target(&url, &resp) else {
                return Ok(None);
            };
            url = next;
            continue;
        }
        if !resp.status().is_success() {
            return Ok(None);
        }
        return Ok(read_limited_bytes(resp, MAX_TEXT_RESPONSE_BYTES).await);
    }
    Ok(None)
}

fn resolve_redirect_target(base: &Url, resp: &reqwest::Response) -> Option<Url> {
    let loc = resp.headers().get("location")?.to_str().ok()?;
    base.join(loc).ok()
}

fn wrap_payload_outcome(provider: &str, payload: ProviderPayloadResult) -> ProviderOutcome {
    match payload {
        ProviderPayloadResult::Parsed(tier, lyrics) if !lyrics.lines.is_empty() => {
            ProviderOutcome::Hit(ProviderHit {
                tier,
                entry: LyricsCacheEntry {
                    provider: provider.to_owned(),
                    lyrics,
                },
            })
        }
        _ => ProviderOutcome::Miss,
    }
}

fn wrap_matched_payload(
    provider: &str,
    bytes: &[u8],
    meta: LyricsLookupMeta<'_>,
) -> ProviderOutcome {
    if !lyrics_payload_matches(bytes, meta) {
        return ProviderOutcome::Miss;
    }
    wrap_payload_outcome(provider, parse_structured_lyrics_payload(bytes))
}

fn wrap_parsed_lyrics(provider: &str, parsed: ParsedLyrics, plain: bool) -> ProviderOutcome {
    let Some(tier) = classify_sync_tier(&parsed, plain) else {
        return ProviderOutcome::Miss;
    };
    ProviderOutcome::Hit(ProviderHit {
        tier,
        entry: LyricsCacheEntry {
            provider: provider.to_owned(),
            lyrics: parsed,
        },
    })
}

async fn resolve_structured_or_redirect(
    client: &Client,
    provider: &str,
    bytes: &[u8],
    meta: Option<LyricsLookupMeta<'_>>,
) -> ProviderOutcome {
    // Reject direct responses whose embedded track metadata contradicts the requested track.
    if meta.is_some_and(|meta| !lyrics_payload_matches(bytes, meta)) {
        return ProviderOutcome::Miss;
    }
    match parse_structured_lyrics_payload(bytes) {
        ProviderPayloadResult::RedirectUrl(next) => {
            let Ok(url) = Url::parse(&next) else {
                return ProviderOutcome::Miss;
            };
            let Ok(Some(ttml)) = get_https_bytes(client, url, None, TIMEOUT_FAST).await else {
                return ProviderOutcome::Miss;
            };
            wrap_payload_outcome(provider, parse_structured_lyrics_payload(&ttml))
        }
        other => wrap_payload_outcome(provider, other),
    }
}

async fn fetch_binilyrics(client: &Client, req: &LyricsFetchRequestJson) -> ProviderOutcome {
    let title = strip_title_extras(&req.title, false);
    let Some(url) = track_lookup_url(
        "https://lyrics-api.binimum.org/",
        &[
            ("track", title.as_str()),
            ("artist", req.artist.trim()),
            ("album", req.album.trim()),
        ],
        req.duration_seconds,
        &["duration"],
    ) else {
        return ProviderOutcome::Miss;
    };
    let Ok(maybe) = get_https_bytes(client, url, None, TIMEOUT_FAST).await else {
        return ProviderOutcome::Cooldown;
    };
    let Some(bytes) = maybe else {
        return ProviderOutcome::Miss;
    };
    resolve_structured_or_redirect(client, "BiniLyrics", &bytes, Some(lookup_meta(req))).await
}

async fn fetch_betterlyrics(
    client: &Client,
    ctx: &SharedLookupContext,
    endpoint: &str,
    name: &str,
) -> ProviderOutcome {
    let title = strip_title_extras(&ctx.req.title, false);
    let mut params = vec![
        ("s", title.as_str()),
        ("a", ctx.req.artist.trim()),
        ("al", ctx.req.album.trim()),
    ];
    let vid = ctx.req.youtube_video_id.trim();
    if !vid.is_empty() {
        params.push(("v", vid));
    }
    let Some(url) = track_lookup_url(endpoint, &params, ctx.req.duration_seconds, &["d"]) else {
        return ProviderOutcome::Miss;
    };
    let Ok(maybe) = get_https_bytes(client, url, None, TIMEOUT_FAST).await else {
        return ProviderOutcome::Cooldown;
    };
    maybe.map_or(ProviderOutcome::Miss, |b| {
        wrap_matched_payload(name, &b, ctx.meta())
    })
}

async fn fetch_qobuzify(client: &Client, ctx: &SharedLookupContext) -> ProviderOutcome {
    let title = strip_title_extras(&ctx.req.title, false);
    let url = if ctx.spotify_id.is_empty() {
        Url::parse_with_params(
            "https://api.qobuzify.app/v2/track",
            &[("name", title.as_str()), ("artist", ctx.req.artist.trim())],
        )
    } else {
        Url::parse_with_params(
            "https://api.qobuzify.app/v2/track",
            &[("spotifyId", ctx.spotify_id.as_str())],
        )
    };
    let Ok(url) = url else {
        return ProviderOutcome::Miss;
    };
    let Ok(maybe) = get_https_bytes(client, url, None, TIMEOUT_FAST).await else {
        return ProviderOutcome::Cooldown;
    };
    maybe.map_or(ProviderOutcome::Miss, |bytes| {
        if ctx.spotify_id.is_empty() {
            wrap_matched_payload("Qobuzify", &bytes, ctx.meta())
        } else {
            wrap_payload_outcome("Qobuzify", parse_structured_lyrics_payload(&bytes))
        }
    })
}

async fn fetch_paxsenix_apple(client: &Client, ctx: &SharedLookupContext) -> ProviderOutcome {
    let Some(apple_id) = resolve_apple_track_id(client, ctx).await else {
        return ProviderOutcome::Miss;
    };
    for ttml_flag in ["true", "false"] {
        let Ok(url) = Url::parse_with_params(
            "https://lyrics.paxsenix.org/apple-music/lyrics",
            &[("id", apple_id.as_str()), ("ttml", ttml_flag), ("v", "2")],
        ) else {
            continue;
        };
        let Ok(maybe) = get_https_bytes(client, url, None, TIMEOUT_FAST).await else {
            return ProviderOutcome::Cooldown;
        };
        if let Some(bytes) = maybe {
            let out = resolve_structured_or_redirect(client, "PaxSenix", &bytes, None).await;
            if !matches!(out, ProviderOutcome::Miss) {
                return out;
            }
        }
    }
    ProviderOutcome::Miss
}

async fn resolve_apple_track_id(client: &Client, ctx: &SharedLookupContext) -> Option<String> {
    let q = clean_query(&ctx.req.title, &ctx.req.artist, " ");
    if let Ok(url) = Url::parse_with_params(
        "https://lyrics.paxsenix.org/apple-music/search",
        &[("q", q.as_str())],
    ) && let Ok(Some(bytes)) = get_https_bytes(client, url, None, TIMEOUT_FAST).await
        && let Some(id) = select_catalog_track_id(&bytes, ctx.meta())
    {
        return Some(id);
    }
    let url = Url::parse_with_params(
        "https://itunes.apple.com/search",
        &[("term", q.as_str()), ("entity", "song"), ("limit", "5")],
    )
    .ok()?;
    let bytes = get_https_bytes(client, url, None, TIMEOUT_FAST)
        .await
        .ok()??;
    select_catalog_track_id(&bytes, ctx.meta())
}

async fn fetch_paxsenix_spotify(client: &Client, ctx: &SharedLookupContext) -> ProviderOutcome {
    let sid = resolve_paxsenix_spotify_id(client, ctx).await;
    let title = strip_title_extras(&ctx.req.title, false);
    let url = if sid.is_empty() {
        track_lookup_url(
            "https://lyrics.paxsenix.org/spotify/lyrics",
            &[("t", title.as_str()), ("a", ctx.req.artist.trim())],
            ctx.req.duration_seconds,
            &["d"],
        )
    } else {
        Url::parse_with_params(
            "https://lyrics.paxsenix.org/spotify/lyrics",
            &[("id", sid.as_str())],
        )
        .ok()
    };
    let Some(parsed_url) = url else {
        return ProviderOutcome::Miss;
    };
    let Ok(maybe) = get_https_bytes(client, parsed_url, None, TIMEOUT_FAST).await else {
        return ProviderOutcome::Cooldown;
    };
    maybe.map_or(ProviderOutcome::Miss, |b| {
        if sid.is_empty() {
            wrap_matched_payload("PaxSenix: Spotify", &b, ctx.meta())
        } else {
            wrap_payload_outcome("PaxSenix: Spotify", parse_structured_lyrics_payload(&b))
        }
    })
}

async fn resolve_paxsenix_spotify_id(client: &Client, ctx: &SharedLookupContext) -> String {
    let mut sid = ctx.spotify_id.clone();
    if sid.is_empty() {
        let q = clean_query(&ctx.req.title, &ctx.req.artist, " ");
        if let Ok(s_url) = Url::parse_with_params(
            "https://lyrics.paxsenix.org/spotify/search",
            &[("q", q.as_str())],
        ) && let Ok(Some(sb)) = get_https_bytes(client, s_url, None, TIMEOUT_FAST).await
        {
            sid = select_catalog_track_id(&sb, ctx.meta()).unwrap_or_default();
        }
    }
    sid
}

async fn fetch_paxsenix_musixmatch(
    client: &Client,
    req: &LyricsFetchRequestJson,
) -> ProviderOutcome {
    let title = strip_title_extras(&req.title, false);
    for mode in ["word", "line"] {
        let Some(url) = track_lookup_url(
            "https://lyrics.paxsenix.org/musixmatch/lyrics",
            &[
                ("t", title.as_str()),
                ("a", req.artist.trim()),
                ("type", mode),
            ],
            req.duration_seconds,
            &["d"],
        ) else {
            continue;
        };
        let Ok(maybe) = get_https_bytes(client, url, None, TIMEOUT_FAST).await else {
            return ProviderOutcome::Cooldown;
        };
        if let Some(b) = maybe {
            let out = wrap_matched_payload("PaxSenix: Musixmatch", &b, lookup_meta(req));
            if !matches!(out, ProviderOutcome::Miss) {
                return out;
            }
        }
    }
    ProviderOutcome::Miss
}

const LYRICSPLUS_MIRRORS: [&str; 2] = [
    "https://lyricsplus.prjktla.workers.dev/v2/lyrics/get",
    "https://lyrics-plus-backend.vercel.app/v2/lyrics/get",
];

async fn fetch_lyricsplus(client: &Client, req: &LyricsFetchRequestJson) -> ProviderOutcome {
    let title = strip_title_extras(&req.title, false);
    let mut all_err = true;
    for base in LYRICSPLUS_MIRRORS {
        let Some(url) = track_lookup_url(
            base,
            &[
                ("title", title.as_str()),
                ("artist", req.artist.trim()),
                ("album", req.album.trim()),
            ],
            req.duration_seconds,
            &["duration"],
        ) else {
            continue;
        };
        if let Ok(maybe) = get_https_bytes(client, url, None, TIMEOUT_FAST).await {
            all_err = false;
            if let Some(b) = maybe {
                let out = wrap_matched_payload("LyricsPlus", &b, lookup_meta(req));
                if !matches!(out, ProviderOutcome::Miss) {
                    return out;
                }
            }
        }
    }
    if all_err {
        ProviderOutcome::Cooldown
    } else {
        ProviderOutcome::Miss
    }
}

async fn fetch_simpmusic(client: &Client, ctx: &SharedLookupContext) -> ProviderOutcome {
    if let Some(vid) = ctx.resolve_yt_video_id(client).await
        && let Ok(url) = Url::parse(&format!("https://api-lyrics.simpmusic.org/v1/{vid}"))
        && let Ok(Some(b)) = get_https_bytes(client, url, None, TIMEOUT_FAST).await
    {
        let out = wrap_payload_outcome("SimpMusic", parse_simpmusic_payload(&b, ctx.meta()));
        if !matches!(out, ProviderOutcome::Miss) {
            return out;
        }
    }
    let q = clean_query(&ctx.req.title, &ctx.req.artist, " ");
    let Ok(url) = Url::parse_with_params(
        "https://api-lyrics.simpmusic.org/v1/search",
        &[("q", q.as_str())],
    ) else {
        return ProviderOutcome::Miss;
    };
    let Ok(maybe) = get_https_bytes(client, url, None, TIMEOUT_FAST).await else {
        return ProviderOutcome::Cooldown;
    };
    maybe.map_or(ProviderOutcome::Miss, |b| {
        wrap_payload_outcome("SimpMusic", parse_simpmusic_payload(&b, ctx.meta()))
    })
}

async fn fetch_unison(client: &Client, ctx: &SharedLookupContext) -> ProviderOutcome {
    let title = strip_title_extras(&ctx.req.title, false);
    let vid = ctx.resolve_yt_video_id(client).await.unwrap_or_default();
    for base in [
        "https://unison.boidu.dev/lyrics",
        "https://unison.betterlyrics.org/lyrics",
    ] {
        let mut params = vec![("s", title.as_str()), ("a", ctx.req.artist.trim())];
        if !vid.is_empty() {
            params.push(("v", vid.as_str()));
        }
        let Ok(url) = Url::parse_with_params(base, &params) else {
            continue;
        };
        if let Ok(Some(b)) = get_https_bytes(client, url, None, TIMEOUT_FAST).await {
            let out = resolve_structured_or_redirect(client, "Unison", &b, Some(ctx.meta())).await;
            if !matches!(out, ProviderOutcome::Miss) {
                return out;
            }
        }
    }
    ProviderOutcome::Miss
}

async fn fetch_yt_captions_provider(client: &Client, ctx: &SharedLookupContext) -> ProviderOutcome {
    let Some(vid) = ctx.resolve_yt_video_id(client).await else {
        return ProviderOutcome::Miss;
    };
    let Some((_, _, Some(parsed))) = fetch_youtube_subtitles(&vid, &ctx.subtitle_cfg).await else {
        return ProviderOutcome::Miss;
    };
    wrap_parsed_lyrics("YouTube captions", parsed, false)
}

async fn fetch_yt_music_provider(client: &Client, ctx: &SharedLookupContext) -> ProviderOutcome {
    let Some(vid) = ctx.resolve_yt_video_id(client).await else {
        return ProviderOutcome::Miss;
    };
    let Some(browse_id) = resolve_ytm_lyrics_browse_id(client, &vid).await else {
        return ProviderOutcome::Miss;
    };
    let browse_body = serde_json::json!({
        "browseId": browse_id,
        "context": ytm_web_remix_context()
    });
    let Some(browse_bytes) = post_ytm_json(
        client,
        "https://music.youtube.com/youtubei/v1/browse",
        &browse_body,
    )
    .await
    else {
        return ProviderOutcome::Miss;
    };
    wrap_payload_outcome(
        "YouTube Music",
        parse_ytm_browse_lyrics(&browse_bytes, ctx.req.duration_seconds),
    )
}

async fn resolve_ytm_lyrics_browse_id(client: &Client, vid: &str) -> Option<String> {
    let next_body = serde_json::json!({
        "videoId": vid,
        "context": ytm_web_remix_context()
    });
    let next_bytes = post_ytm_json(
        client,
        "https://music.youtube.com/youtubei/v1/next",
        &next_body,
    )
    .await?;
    let browse_id = extract_ytm_lyrics_browse_id(&next_bytes)?;
    Some(browse_id)
}

pub(super) async fn search_ytm_video_id(
    client: &Client,
    meta: LyricsLookupMeta<'_>,
) -> Option<String> {
    let q = clean_query(meta.title, meta.artist, " ");
    let body = serde_json::json!({
        "query": q,
        "params": "EgWKAQIIAWoKEAkQBRAKEAMQBA%3D%3D",
        "context": ytm_web_remix_context()
    });
    let bytes = post_ytm_json(
        client,
        "https://music.youtube.com/youtubei/v1/search",
        &body,
    )
    .await?;
    extract_ytm_search_video_id(&bytes, meta)
        .filter(|id| vnotch_core::media::youtube::is_valid_video_id(id))
}

pub(super) async fn music_player_details(video_id: &str) -> Option<serde_json::Value> {
    let body = serde_json::json!({
        "videoId": video_id,
        "context": ytm_web_remix_context()
    });
    let bytes = post_ytm_json(
        http_client().ok()?,
        "https://music.youtube.com/youtubei/v1/player",
        &body,
    )
    .await?;
    serde_json::from_slice(&bytes).ok()
}

fn ytm_web_remix_context() -> serde_json::Value {
    serde_json::json!({
        "client": {
            "clientName": "WEB_REMIX",
            "clientVersion": "1.20250310.01.00",
            "hl": "en",
            "gl": "US"
        }
    })
}

async fn post_ytm_json(client: &Client, url: &str, payload: &serde_json::Value) -> Option<Vec<u8>> {
    let resp = client
        .post(url)
        .header("Origin", "https://music.youtube.com")
        .header("Referer", "https://music.youtube.com/")
        .timeout(TIMEOUT_FAST)
        .json(payload)
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    read_limited_bytes(resp, MAX_TEXT_RESPONSE_BYTES).await
}

async fn fetch_megalobiz(client: &Client, ctx: &SharedLookupContext) -> ProviderOutcome {
    let q = clean_query(&ctx.req.title, &ctx.req.artist, " ");
    let Ok(search_url) = Url::parse_with_params(
        "https://www.megalobiz.com/search/all",
        &[("qry", q.as_str())],
    ) else {
        return ProviderOutcome::Miss;
    };
    let Ok(maybe_html) =
        get_https_bytes(client, search_url, Some(BROWSER_UA), TIMEOUT_SCRAPE).await
    else {
        return ProviderOutcome::Cooldown;
    };
    let Some(search_html) = maybe_html.and_then(|b| String::from_utf8(b).ok()) else {
        return ProviderOutcome::Miss;
    };
    let Some(href) = extract_megalobiz_href(&search_html, ctx.meta()) else {
        return ProviderOutcome::Miss;
    };
    let Ok(page_url) = Url::parse(&format!("https://www.megalobiz.com{href}")) else {
        return ProviderOutcome::Miss;
    };
    let Ok(Some(page_bytes)) =
        get_https_bytes(client, page_url, Some(BROWSER_UA), TIMEOUT_SCRAPE).await
    else {
        return ProviderOutcome::Miss;
    };
    let Ok(page_html) = std::str::from_utf8(&page_bytes) else {
        return ProviderOutcome::Miss;
    };
    wrap_payload_outcome("Megalobiz", extract_megalobiz_lrc(page_html))
}

async fn fetch_kugou(client: &Client, req: &LyricsFetchRequestJson) -> ProviderOutcome {
    let kw = clean_query(&req.title, &req.artist, " - ");
    let Some(search_url) = track_lookup_url(
        "https://lyrics.kugou.com/search",
        &[
            ("ver", "1"),
            ("man", "yes"),
            ("client", "pc"),
            ("keyword", kw.as_str()),
            ("hash", ""),
        ],
        req.duration_seconds.saturating_mul(1000),
        &["duration"],
    ) else {
        return ProviderOutcome::Miss;
    };
    let Ok(maybe_bytes) = get_https_bytes(client, search_url, None, TIMEOUT_FAST).await else {
        return ProviderOutcome::Cooldown;
    };
    let Some(bytes) = maybe_bytes else {
        return ProviderOutcome::Miss;
    };
    let Some((id, key)) = select_kugou_candidate(&bytes, req) else {
        return ProviderOutcome::Miss;
    };
    fetch_kugou_download(client, &id, &key).await
}

fn select_kugou_candidate(bytes: &[u8], req: &LyricsFetchRequestJson) -> Option<(String, String)> {
    let Ok(mut root) = serde_json::from_slice::<serde_json::Value>(bytes) else {
        return None;
    };
    let candidates = root
        .get_mut("candidates")
        .and_then(serde_json::Value::as_array_mut)?;
    candidates.retain(|candidate| lyrics_candidate_matches(candidate, lookup_meta(req)));
    let Ok(bytes) = serde_json::to_vec(&root) else {
        return None;
    };
    let Ok(sel) = catalog_select(&bytes, CatalogKind::KugouKey, &catalog_query(req)) else {
        return None;
    };
    Some((sel.text, sel.key))
}

async fn fetch_kugou_download(client: &Client, id: &str, accesskey: &str) -> ProviderOutcome {
    if id.is_empty() || accesskey.is_empty() {
        return ProviderOutcome::Miss;
    }
    for fmt in ["krc", "lrc"] {
        let Ok(dl_url) = Url::parse_with_params(
            "https://lyrics.kugou.com/download",
            &[
                ("ver", "1"),
                ("client", "pc"),
                ("id", id),
                ("accesskey", accesskey),
                ("fmt", fmt),
                ("charset", "utf8"),
            ],
        ) else {
            continue;
        };
        let Ok(maybe) = get_https_bytes(client, dl_url, None, TIMEOUT_FAST).await else {
            return ProviderOutcome::Cooldown;
        };
        if let Some(bytes) = maybe {
            let out = parse_kugou_download_bytes(&bytes, fmt == "krc");
            if !matches!(out, ProviderOutcome::Miss) {
                return out;
            }
        }
    }
    ProviderOutcome::Miss
}

fn parse_kugou_download_bytes(dl_bytes: &[u8], is_krc: bool) -> ProviderOutcome {
    let Ok(dl_str) = std::str::from_utf8(dl_bytes) else {
        return ProviderOutcome::Miss;
    };
    let Ok(parsed_dl) = parse_youtube_payload(YoutubeParseKind::CatalogKugouDownload, dl_str)
    else {
        return ProviderOutcome::Miss;
    };
    let Some(b64) = parsed_dl.rows.first().map(|r| r.fields[0].as_str()) else {
        return ProviderOutcome::Miss;
    };
    let Some(raw) = decode_base64(b64) else {
        return ProviderOutcome::Miss;
    };
    if is_krc {
        let Ok(plain) = decode_krc_to_utf8(&raw, MAX_TEXT_RESPONSE_BYTES) else {
            return ProviderOutcome::Miss;
        };
        let Ok(parsed) = parse_lyrics(plain.as_bytes(), false, LyricFormatKind::KugouKrc) else {
            return ProviderOutcome::Miss;
        };
        wrap_parsed_lyrics("KuGou", parsed, false)
    } else {
        wrap_payload_outcome("KuGou", parse_structured_lyrics_payload(&raw))
    }
}

async fn fetch_lrclib_candidates(client: &Client, req: &LyricsFetchRequestJson) -> ProviderOutcome {
    for (q_title, q_artist) in generate_search_candidates(&req.title, &req.artist) {
        let out = fetch_lrclib_one(client, (&q_title, &q_artist), req).await;
        if !matches!(out, ProviderOutcome::Miss) {
            return out;
        }
    }
    ProviderOutcome::Miss
}

async fn fetch_lrclib_one(
    client: &Client,
    title_artist: (&str, &str),
    req: &LyricsFetchRequestJson,
) -> ProviderOutcome {
    let (title, artist) = title_artist;
    if req.duration_seconds > 0 && !artist.trim().is_empty() {
        let hit = fetch_lrclib_exact(client, title, artist, req).await;
        if !matches!(hit, ProviderOutcome::Miss) {
            return hit;
        }
    }
    fetch_lrclib_search(client, title, artist, req).await
}

async fn fetch_lrclib_exact(
    client: &Client,
    title: &str,
    artist: &str,
    req: &LyricsFetchRequestJson,
) -> ProviderOutcome {
    let dur = req.duration_seconds.to_string();
    let Ok(url) = Url::parse_with_params(
        "https://lrclib.net/api/get",
        &[
            ("track_name", title),
            ("artist_name", artist),
            ("album_name", req.album.as_str()),
            ("duration", dur.as_str()),
        ],
    ) else {
        return ProviderOutcome::Miss;
    };
    let Ok(maybe) = get_https_bytes(client, url, None, TIMEOUT_FAST).await else {
        return ProviderOutcome::Cooldown;
    };
    maybe.map_or(ProviderOutcome::Miss, |b| {
        let Ok(item) = serde_json::from_slice::<serde_json::Value>(&b) else {
            return ProviderOutcome::Miss;
        };
        pick_best_lrclib_item(
            &[item],
            LyricsLookupMeta {
                title: &req.title,
                artist: &req.artist,
                duration_secs: req.duration_seconds,
            },
        )
    })
}

async fn fetch_lrclib_search(
    client: &Client,
    title: &str,
    artist: &str,
    req: &LyricsFetchRequestJson,
) -> ProviderOutcome {
    let Ok(url) = Url::parse_with_params(
        "https://lrclib.net/api/search",
        &[("track_name", title), ("artist_name", artist)],
    ) else {
        return ProviderOutcome::Miss;
    };
    let Ok(maybe) = get_https_bytes(client, url, None, TIMEOUT_FAST).await else {
        return ProviderOutcome::Cooldown;
    };
    let Some(bytes) = maybe else {
        return ProviderOutcome::Miss;
    };
    let Ok(arr) = serde_json::from_slice::<Vec<serde_json::Value>>(&bytes) else {
        return ProviderOutcome::Miss;
    };
    pick_best_lrclib_item(
        &arr,
        LyricsLookupMeta {
            title: &req.title,
            artist: &req.artist,
            duration_secs: req.duration_seconds,
        },
    )
}

fn pick_best_lrclib_item(
    items: &[serde_json::Value],
    meta: LyricsLookupMeta<'_>,
) -> ProviderOutcome {
    let mut best: Option<(i64, &str)> = None;
    for item in items {
        if !lyrics_candidate_matches(item, meta) {
            continue;
        }
        let Some(synced) = item
            .get("syncedLyrics")
            .and_then(serde_json::Value::as_str)
            .filter(|s| !s.trim().is_empty())
        else {
            continue;
        };
        let Some(diff) = lrclib_duration_diff(item, meta.duration_secs) else {
            continue;
        };
        if best.is_none_or(|(b_diff, _)| diff < b_diff) {
            best = Some((diff, synced));
        }
    }
    best.map_or(ProviderOutcome::Miss, |(_, s)| {
        wrap_payload_outcome("LRCLIB", parse_structured_lyrics_payload(s.as_bytes()))
    })
}

fn lrclib_duration_diff(item: &serde_json::Value, target_secs: i64) -> Option<i64> {
    let cand = item
        .get("duration")
        .and_then(serde_json::Value::as_f64)
        .unwrap_or(0.0);
    if target_secs <= 0 || cand <= 0.0 {
        return Some(0);
    }
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_precision_loss,
        reason = "Duration diff in seconds fits in f64/i64"
    )]
    let diff = (cand - (target_secs as f64)).abs() as i64;
    (diff <= 15).then_some(diff)
}

pub(crate) async fn fetch_musixmatch_token(client: &Client) -> Option<String> {
    let url = Url::parse(
        "https://apic-desktop.musixmatch.com/ws/1.1/token.get?app_id=web-desktop-app-v1.0",
    )
    .ok()?;
    let bytes = send_mxm_bytes(client, url).await?;
    let root: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    root.get("message")?
        .get("body")?
        .get("user_token")?
        .as_str()
        .map(str::trim)
        .filter(|t| !t.is_empty() && *t != "UpgradeOnlyUpgradeOnlyUpgradeOnlyUpgradeOnly")
        .map(str::to_owned)
}

async fn send_mxm_bytes(client: &Client, url: Url) -> Option<Vec<u8>> {
    let resp = client
        .get(url)
        .header("User-Agent", BROWSER_UA)
        .header("Cookie", "AWSELBCORS=0; AWSELB=0")
        .header("Accept", "application/json")
        .timeout(TIMEOUT_FAST)
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    read_limited_bytes(resp, MAX_TEXT_RESPONSE_BYTES).await
}

async fn fetch_musixmatch_direct(client: &Client, ctx: &SharedLookupContext) -> ProviderOutcome {
    let Some(token) = ctx.host.get_or_fetch_mxm_token(client).await else {
        return ProviderOutcome::Miss;
    };
    let title = strip_title_extras(&ctx.req.title, false);
    let Some(url) = track_lookup_url(
        "https://apic-desktop.musixmatch.com/ws/1.1/macro.subtitles.get",
        &[
            ("format", "json"),
            ("namespace", "lyrics_richsynched"),
            ("subtitle_format", "lrc"),
            ("app_id", "web-desktop-app-v1.0"),
            ("usertoken", token.as_str()),
            ("q_artist", ctx.req.artist.trim()),
            ("q_track", title.as_str()),
        ],
        ctx.req.duration_seconds,
        &["q_duration", "f_subtitle_length"],
    ) else {
        return ProviderOutcome::Miss;
    };
    let Some(bytes) = send_mxm_bytes(client, url).await else {
        return ProviderOutcome::Miss;
    };
    resolve_mxm_macro_outcome(
        client,
        &token,
        parse_musixmatch_macro_payload(&bytes, ctx.meta()),
    )
    .await
}

async fn resolve_mxm_macro_outcome(
    client: &Client,
    token: &str,
    macro_res: MusixmatchMacroResult,
) -> ProviderOutcome {
    match macro_res {
        MusixmatchMacroResult::Lyrics(tier, lyrics) => ProviderOutcome::Hit(ProviderHit {
            tier,
            entry: LyricsCacheEntry {
                provider: "Musixmatch".to_owned(),
                lyrics,
            },
        }),
        MusixmatchMacroResult::NeedsRichsyncFetch {
            track_id,
            line_fallback,
        } => {
            if let Some(rich) = fetch_mxm_richsync_by_id(client, token, track_id).await {
                return wrap_parsed_lyrics("Musixmatch", rich, false);
            }
            line_fallback.map_or(ProviderOutcome::Miss, |fb| {
                wrap_parsed_lyrics("Musixmatch", fb, false)
            })
        }
        MusixmatchMacroResult::Empty => ProviderOutcome::Miss,
    }
}

async fn fetch_mxm_richsync_by_id(
    client: &Client,
    token: &str,
    track_id: i64,
) -> Option<ParsedLyrics> {
    let tid = track_id.to_string();
    let url = Url::parse_with_params(
        "https://apic-desktop.musixmatch.com/ws/1.1/track.richsync.get",
        &[
            ("format", "json"),
            ("app_id", "web-desktop-app-v1.0"),
            ("usertoken", token),
            ("track_id", tid.as_str()),
        ],
    )
    .ok()?;
    let bytes = send_mxm_bytes(client, url).await?;
    parse_musixmatch_richsync_envelope(&bytes)
}

async fn fetch_genius(client: &Client, ctx: &SharedLookupContext) -> ProviderOutcome {
    let q = clean_query(&ctx.req.title, &ctx.req.artist, " ");
    let Ok(search_url) =
        Url::parse_with_params("https://genius.com/api/search/multi", &[("q", q.as_str())])
    else {
        return ProviderOutcome::Miss;
    };
    let Ok(maybe_search) =
        get_https_bytes(client, search_url, Some(BROWSER_UA), TIMEOUT_SCRAPE).await
    else {
        return ProviderOutcome::Cooldown;
    };
    let Some(search_bytes) = maybe_search else {
        return ProviderOutcome::Miss;
    };
    let Some(song_url_str) = extract_genius_song_url(&search_bytes, ctx.meta()) else {
        return ProviderOutcome::Miss;
    };
    let Ok(song_url) = Url::parse(&song_url_str) else {
        return ProviderOutcome::Miss;
    };
    let Ok(Some(html_bytes)) =
        get_https_bytes(client, song_url, Some(BROWSER_UA), TIMEOUT_SCRAPE).await
    else {
        return ProviderOutcome::Miss;
    };
    let Ok(html) = std::str::from_utf8(&html_bytes) else {
        return ProviderOutcome::Miss;
    };
    wrap_payload_outcome(
        "Genius",
        extract_genius_lyrics_html(html, ctx.req.duration_seconds),
    )
}

fn clean_query(title: &str, artist: &str, sep: &str) -> String {
    let t = strip_title_extras(title, false);
    let a = lyrics_normalize_for_matching(artist);
    if a.is_empty() {
        t
    } else {
        format!("{a}{sep}{t}")
    }
}

fn lookup_meta(req: &LyricsFetchRequestJson) -> LyricsLookupMeta<'_> {
    LyricsLookupMeta {
        title: req.title.trim(),
        artist: req.artist.trim(),
        duration_secs: req.duration_seconds,
    }
}

fn catalog_query(req: &LyricsFetchRequestJson) -> CatalogQuery<'_> {
    CatalogQuery {
        title: req.title.trim(),
        artist: req.artist.trim(),
        album: req.album.trim(),
        target_ms: req.duration_seconds.max(0) * 1000,
        context_bytes: &[],
        context_id: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIRECT_TEST_PROVIDERS: [&str; 8] = [
        "BiniLyrics",
        "BetterLyrics",
        "BetterLyrics Portato",
        "Qobuzify",
        "PaxSenix: Spotify",
        "PaxSenix: Musixmatch",
        "LyricsPlus",
        "Unison",
    ];

    #[test]
    fn direct_providers_reject_mismatched_identity_and_accept_metadata_less_payloads() {
        let meta = LyricsLookupMeta {
            title: "Nothing 4 Free",
            artist: "Stick",
            duration_secs: 158,
        };
        for provider in DIRECT_TEST_PROVIDERS {
            for artist in ["Other Artist", "Stick Tribute", ""] {
                let bytes = serde_json::to_vec(&serde_json::json!({
                    "title": meta.title, "artist": artist, "syncedLyrics": "[00:01.00]wrong"
                }))
                .unwrap();
                assert!(matches!(
                    wrap_matched_payload(provider, &bytes, meta),
                    ProviderOutcome::Miss
                ));
            }
            assert!(matches!(
                wrap_matched_payload(provider, b"[00:01.00]<00:01.00>Hi <00:01.50>there", meta),
                ProviderOutcome::Hit(_)
            ));
            for artist in [meta.artist, "Stick, Guest"] {
                let bytes = serde_json::to_vec(&serde_json::json!({
                    "title": meta.title, "artist": artist, "syncedLyrics": "[00:01.00]correct"
                }))
                .unwrap();
                assert!(matches!(
                    wrap_matched_payload(provider, &bytes, meta),
                    ProviderOutcome::Hit(_)
                ));
            }
        }
    }

    #[test]
    fn kugou_metadata_does_not_match_partial_titles_or_other_singers() {
        let meta = LyricsLookupMeta {
            title: "Emdiroi",
            artist: "Luan Yungg",
            duration_secs: 173,
        };
        for (song, singer) in [(meta.title, "Other Artist"), ("Emdiroi Again", meta.artist)] {
            assert!(!lyrics_candidate_matches(
                &serde_json::json!({
                    "song": song, "singer": singer, "duration": 173_000
                }),
                meta
            ));
        }
        assert!(lyrics_candidate_matches(
            &serde_json::json!({
                "song": meta.title, "singer": meta.artist, "duration": 173_000
            }),
            meta
        ));
    }

    #[test]
    fn preview_search_accepts_full_length_lyrics_only_for_the_matching_artist() {
        let meta = LyricsLookupMeta {
            title: "Track",
            artist: "Artist",
            duration_secs: 0,
        };
        let mut item = serde_json::json!({
            "trackName": "Track", "artistName": "Other", "duration": 192,
            "syncedLyrics": "[00:01.00]Line one\n[00:12.00]Line two"
        });
        assert!(matches!(
            pick_best_lrclib_item(std::slice::from_ref(&item), meta),
            ProviderOutcome::Miss
        ));
        item["artistName"] = serde_json::json!("Artist");
        assert!(matches!(
            pick_best_lrclib_item(&[item], meta),
            ProviderOutcome::Hit(_)
        ));
    }

    #[test]
    fn lrclib_search_keeps_original_artist_when_query_falls_back_to_title_only() {
        let meta = LyricsLookupMeta {
            title: "NHIEULUC - Remix Version",
            artist: "kidsai",
            duration_secs: 188,
        };
        let wrong = serde_json::json!({
            "trackName": meta.title, "artistName": "Other Artist", "duration": 188,
            "syncedLyrics": "[00:01.00] Wrong lyrics"
        });
        assert!(matches!(
            pick_best_lrclib_item(std::slice::from_ref(&wrong), meta),
            ProviderOutcome::Miss
        ));
        let right = serde_json::json!({
            "trackName": meta.title, "artistName": "kidsai", "duration": 190,
            "syncedLyrics": "[00:01.00] Correct lyrics"
        });
        assert!(matches!(pick_best_lrclib_item(&[wrong, right], meta),
            ProviderOutcome::Hit(ref hit) if hit.entry.lyrics.text.contains("Correct lyrics")));
    }
}
