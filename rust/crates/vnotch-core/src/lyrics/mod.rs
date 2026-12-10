//! Pure safe synced/word-timed lyrics parsing, normalization, brightness, and caching (`M10`).

pub mod brightness;
pub mod cache;
pub mod krc;
pub mod matching;
pub mod parser;
pub mod provider;
pub mod provider_formats;
pub mod provider_scrapers;
pub mod timeline;

pub use brightness::apply_brightness_bgra;
pub use cache::BoundedLruCache;
pub use krc::{decode_krc_payload, decode_krc_to_utf8};
pub use matching::{
    NetEaseScoreInput, clean_artist_span, contains_whole_phrase, is_credit_header_line,
    is_generic_platform_name, lyrics_normalize_for_matching, score_netease_candidate,
    strip_title_extras,
};
pub use parser::{
    LyricFormatKind, MAX_LYRICS_INPUT_BYTES, ParsedLyricLine, ParsedLyricWord, ParsedLyrics,
    clamp_youtube_xml_timestamp, decode_html_entities, normalize_cue_text, parse_enhanced,
    parse_lrc_mux_response, parse_lyrics, try_parse_lrc_line,
};
pub use provider::{
    LYRICS_PROVIDER_COUNT, LyricsProvider, LyricsRaceArbiter, LyricsSyncTier, classify_sync_tier,
    generate_search_candidates, normalize_provider_order, parse_provider_order,
};
pub use provider_formats::{
    ProviderPayloadResult, parse_musixmatch_richsync_str, parse_structured_lyrics_payload,
};
pub use provider_scrapers::{
    LyricsLookupMeta, MusixmatchMacroResult, extract_genius_lyrics_html, extract_genius_song_url,
    extract_megalobiz_href, extract_megalobiz_lrc, extract_ytm_lyrics_browse_id,
    extract_ytm_search_video_id, lyrics_candidate_matches, lyrics_payload_matches,
    parse_musixmatch_macro_payload, parse_musixmatch_richsync_envelope, parse_plain_lyrics_lines,
    parse_simpmusic_payload, parse_ytm_browse_lyrics, select_catalog_track_id,
};
pub use timeline::{
    LYRIC_TIMELINE_FLAG_PLAYING, LYRIC_TIMELINE_FLAG_WORD_KARAOKE, LyricTimelineEval,
    eval_lyric_timeline, find_active_lyric_index,
};
