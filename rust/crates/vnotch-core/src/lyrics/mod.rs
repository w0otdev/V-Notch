//! Pure safe synced/word-timed lyrics parsing, normalization, brightness, and caching (`M10`).

pub mod brightness;
pub mod cache;
pub mod krc;
pub mod matching;
pub mod parser;
pub mod provider;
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
    LyricsProvider, generate_search_candidates, normalize_provider_order, parse_provider_order,
};
pub use timeline::{
    LYRIC_TIMELINE_FLAG_PLAYING, LYRIC_TIMELINE_FLAG_WORD_KARAOKE, LyricTimelineEval,
    eval_lyric_timeline, find_active_lyric_index,
};
