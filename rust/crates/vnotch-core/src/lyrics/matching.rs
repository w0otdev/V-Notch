//! Lyrics title/artist normalization, credit-line detection, and candidate scoring.

pub use crate::foundation::catalog_match::{
    NetEaseScoreInput, clean_artist_span, contains_whole_phrase, is_generic_platform_name,
    lyrics_normalize_for_matching, score_netease_candidate,
};

const TICKS_PER_15_SECONDS: i64 = 150_000_000;

/// Strips trailing video/edition suffixes (`(...)`, `[...]`, `| Official...`, `- Live...`) from track titles.
#[must_use]
pub fn strip_title_extras(title: &str, is_turkic: bool) -> String {
    if title.is_empty() {
        return String::new();
    }
    if title.trim().is_empty() {
        return title.to_owned();
    }

    let mut buf = strip_bracketed_segments(title);
    cut_at_pipe_suffix(&mut buf, is_turkic);
    cut_at_dash_suffix(&mut buf, is_turkic);

    let trimmed = buf.trim();
    if trimmed.is_empty() {
        title.trim().to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn strip_bracketed_segments(title: &str) -> String {
    let chars: Vec<char> = title.chars().collect();
    let mut out = String::with_capacity(title.len());
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        if (ch == '(' || ch == '[')
            && let Some(rel_close) = chars[i + 1..].iter().position(|&c| c == ')' || c == ']')
        {
            while out.chars().next_back().is_some_and(char::is_whitespace) {
                out.pop();
            }
            i = i + 1 + rel_close + 1;
            continue;
        }
        out.push(ch);
        i += 1;
    }
    out
}

fn cut_at_pipe_suffix(buf: &mut String, is_turkic: bool) {
    let bytes = buf.as_bytes();
    for (idx, &b) in bytes.iter().enumerate() {
        if b == b'|' {
            let rem = buf[idx + 1..].trim_start();
            if is_video_pipe_suffix(rem, is_turkic) {
                let cut = buf[..idx].trim_end().len();
                buf.truncate(cut);
                return;
            }
        }
    }
}

fn cut_at_dash_suffix(buf: &mut String, is_turkic: bool) {
    let bytes = buf.as_bytes();
    for (idx, &b) in bytes.iter().enumerate() {
        if b == b'-' {
            let rem = buf[idx + 1..].trim_start();
            if is_recording_dash_suffix(rem, is_turkic) {
                let cut = buf[..idx].trim_end().len();
                buf.truncate(cut);
                return;
            }
        }
    }
}

#[derive(Clone, Copy)]
enum TurkicRule {
    Standard,
    StrictTurkicI,
    RelaxedTurkicI,
}

fn starts_with_pattern_culture_aware(s: &str, pattern: &str, rule: TurkicRule) -> bool {
    let mut sc = s.chars();
    for p in pattern.chars() {
        let Some(ch) = sc.next() else {
            return false;
        };
        let ok = match (p, rule) {
            ('i', TurkicRule::StrictTurkicI) => ch == 'i' || ch == '\u{0130}',
            ('I', TurkicRule::StrictTurkicI) => ch == 'I' || ch == '\u{0131}',
            ('i' | 'I', _) => ch == 'i' || ch == 'I' || ch == '\u{0130}',
            _ => ch.eq_ignore_ascii_case(&p),
        };
        if !ok {
            return false;
        }
    }
    true
}

fn starts_with_track_no_digits(s: &str) -> bool {
    let Some(rest) = s
        .get(..5)
        .filter(|p| p.eq_ignore_ascii_case("track"))
        .map(|_| s[5..].trim_start())
    else {
        return false;
    };
    let Some(after_no) = rest
        .get(..3)
        .filter(|p| p.eq_ignore_ascii_case("no."))
        .map(|_| &rest[3..])
    else {
        return false;
    };
    after_no.as_bytes().first().is_some_and(u8::is_ascii_digit)
}

const CREDIT_PREFIXES: [&str; 25] = [
    "作词",
    "作曲",
    "编曲",
    "制作人",
    "混音",
    "母带",
    "和声",
    "吉他",
    "录音",
    "统筹",
    "监制",
    "出品",
    "发行",
    "词",
    "曲",
    "原唱",
    "翻唱",
    "歌词贡献者",
    "曲绘",
    "lyricist",
    "composer",
    "arranger",
    "producer",
    "written by",
    "produced by",
];

fn is_video_pipe_suffix(s: &str, is_turkic: bool) -> bool {
    let relaxed = if is_turkic {
        TurkicRule::RelaxedTurkicI
    } else {
        TurkicRule::Standard
    };
    let strict = if is_turkic {
        TurkicRule::StrictTurkicI
    } else {
        TurkicRule::Standard
    };
    starts_with_pattern_culture_aware(s, "Official", relaxed)
        || starts_with_pattern_culture_aware(s, "MV", relaxed)
        || starts_with_pattern_culture_aware(s, "Music Video", strict)
        || starts_with_pattern_culture_aware(s, "Visualizer", strict)
        || starts_with_pattern_culture_aware(s, "Lyric Video", strict)
        || starts_with_pattern_culture_aware(s, "Audio", strict)
        || starts_with_track_no_digits(s)
}

fn is_recording_dash_suffix(s: &str, is_turkic: bool) -> bool {
    const PREFIXES: [&str; 10] = [
        "Remaster",
        "Live",
        "Acoustic",
        "Radio Edit",
        "Bonus Track",
        "Single Version",
        "Instrumental",
        "Deluxe",
        "Mono",
        "Stereo",
    ];
    let strict = if is_turkic {
        TurkicRule::StrictTurkicI
    } else {
        TurkicRule::Standard
    };
    PREFIXES
        .iter()
        .any(|p| starts_with_pattern_culture_aware(s, p, strict))
}

/// Returns `true` if `text` at `time_ticks` is an early metadata/credit header line (`vn_lyrics_is_credit_header_line`).
#[must_use]
pub fn is_credit_header_line(text: &str, time_ticks: i64) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() || (trimmed.starts_with('{') && trimmed.ends_with('}')) {
        return true;
    }
    if time_ticks > TICKS_PER_15_SECONDS {
        return false;
    }
    let Some(colon_pos) = trimmed
        .char_indices()
        .take(24)
        .find(|&(_, ch)| ch == ':' || ch == '：')
        .map(|(idx, _)| idx)
    else {
        return false;
    };
    if colon_pos == 0 {
        return false;
    }
    let prefix = trimmed[..colon_pos].trim();
    CREDIT_PREFIXES
        .iter()
        .any(|kw| contains_substring_ascii_icase(prefix, kw))
}

fn contains_substring_ascii_icase(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    if needle.is_ascii() && haystack.is_ascii() {
        let hb = haystack.as_bytes();
        let nb = needle.as_bytes();
        return hb.len() >= nb.len() && hb.windows(nb.len()).any(|w| w.eq_ignore_ascii_case(nb));
    }
    let h_chars: Vec<char> = haystack.chars().map(|c| c.to_ascii_lowercase()).collect();
    let n_chars: Vec<char> = needle.chars().map(|c| c.to_ascii_lowercase()).collect();
    h_chars.len() >= n_chars.len()
        && h_chars
            .windows(n_chars.len())
            .any(|w| w == n_chars.as_slice())
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn strip_title_and_credit_header_match_contract() {
        assert_eq!(
            strip_title_extras("Đêm Nay (Official Video) [Remastered]", false),
            "Đêm Nay"
        );
        assert_eq!(
            strip_title_extras("Song Title - Live at Wembley", false),
            "Song Title"
        );
        assert_eq!(strip_title_extras("Café del Mar", false), "Café del Mar");
        assert!(is_credit_header_line("作曲: John Doe", 50_000_000));
        assert!(!is_credit_header_line(
            "作曲: Not credit after 15s",
            160_000_000
        ));
    }

    fn miri_safe_proptest_config() -> ProptestConfig {
        #[cfg(miri)]
        {
            ProptestConfig {
                cases: 8,
                failure_persistence: None,
                ..ProptestConfig::default()
            }
        }
        #[cfg(not(miri))]
        {
            ProptestConfig::default()
        }
    }

    proptest! {
        #![proptest_config(miri_safe_proptest_config())]

        #[test]
        fn normalization_and_title_strip_never_panic(raw in ".*") {
            let _ = lyrics_normalize_for_matching(&raw);
            let _ = strip_title_extras(&raw, false);
            let _ = strip_title_extras(&raw, true);
            let _ = is_credit_header_line(&raw, 0);
        }
    }
}
