//! Lyrics provider ordering and search candidate generation.

use super::matching::{clean_artist_span, is_generic_platform_name, strip_title_extras};

/// Supported synced lyrics providers ordered by default preference.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LyricsProvider {
    /// AMLL TTML community database.
    AmllTtmlDb = 0,
    /// `NetEase` Cloud Music.
    NetEase = 1,
    /// Kugou Music.
    Kugou = 2,
    /// QQ Music.
    QqMusic = 3,
    /// LRCLIB.
    Lrclib = 4,
    /// lrc mux aggregator.
    LrcMux = 5,
}

impl LyricsProvider {
    /// Canonical display strings matching `LyricsProviderOrder.cpp`.
    pub const NAMES: [&'static str; 6] = [
        "AMLL TTML DB",
        "NetEase",
        "Kugou",
        "QQ Music",
        "LRCLIB",
        "lrc mux",
    ];

    /// Display name for this provider.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        Self::NAMES[self as usize]
    }
}

const LEGACY_ORDER_1: &str = "LRCLIB,NetEase,lrc mux";
const LEGACY_ORDER_2: &str = "NetEase,Kugou,QQ Music,LRCLIB,lrc mux";

/// Parses a comma-separated lyrics provider preference string into 6 deduplicated provider indices (`0..6`).
#[must_use]
pub fn parse_provider_order(raw: Option<&str>) -> Vec<u8> {
    let Some(input) = raw else {
        return (0..6).collect();
    };
    if input == LEGACY_ORDER_1 || input == LEGACY_ORDER_2 {
        return (0..6).collect();
    }

    let mut seen_mask = 0u8;
    let mut order = Vec::with_capacity(6);
    if !input.is_empty() {
        for raw_token in input.split(',') {
            let token = raw_token.trim();
            if let Some((idx, _)) = LyricsProvider::NAMES
                .iter()
                .enumerate()
                .find(|&(_, &name)| name == token)
            {
                let bit = 1u8 << idx;
                if (seen_mask & bit) == 0 {
                    seen_mask |= bit;
                    #[allow(clippy::cast_possible_truncation, reason = "idx is in 0..6")]
                    order.push(idx as u8);
                }
            }
        }
    }

    for idx in 0..6u8 {
        if (seen_mask & (1u8 << idx)) == 0 {
            order.push(idx);
        }
    }
    order
}

/// Normalizes a provider preference string into ordered provider display names.
#[must_use]
pub fn normalize_provider_order(raw: Option<&str>) -> Vec<&'static str> {
    parse_provider_order(raw)
        .into_iter()
        .map(|idx| LyricsProvider::NAMES[usize::from(idx)])
        .collect()
}

/// Generates deduplicated `(track, artist)` search candidates for LRCLIB / lrc mux queries.
#[must_use]
pub fn generate_search_candidates(track_name: &str, artist_name: &str) -> Vec<(String, String)> {
    let mut candidates: Vec<(String, String)> = Vec::new();
    let add = |candidates: &mut Vec<(String, String)>, t: &str, a: &str| {
        let clean_t = strip_title_extras(t, false);
        if clean_t.trim().is_empty() {
            return;
        }
        let mut clean_a = clean_artist_span(a);
        if is_generic_platform_name(clean_a) {
            clean_a = "";
        }
        let dup = candidates
            .iter()
            .any(|(ct, ca)| ct.eq_ignore_ascii_case(&clean_t) && ca.eq_ignore_ascii_case(clean_a));
        if !dup {
            candidates.push((clean_t, clean_a.to_owned()));
        }
    };

    add(&mut candidates, track_name, artist_name);
    let c_track = strip_title_extras(track_name, false);
    let c_artist = clean_artist_span(artist_name);
    add(&mut candidates, &c_track, c_artist);
    decompose_pipes(&c_track, &mut candidates, &add);
    decompose_dashes(track_name, &mut candidates, &add);
    if !c_track.is_empty() {
        add(&mut candidates, &c_track, "");
    }
    candidates
}

type CandidateAdder<'a> = &'a dyn Fn(&mut Vec<(String, String)>, &str, &str);

fn decompose_pipes(c_track: &str, candidates: &mut Vec<(String, String)>, add: CandidateAdder<'_>) {
    if !c_track.contains('|') {
        return;
    }
    let parts: Vec<&str> = c_track
        .split('|')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if parts.len() == 2 {
        add(candidates, parts[1], parts[0]);
        add(candidates, parts[0], parts[1]);
    } else if parts.len() > 2 {
        add(candidates, parts[1], parts[0]);
        add(candidates, parts[0], parts[1]);
        let joined = parts[1..].join(" ");
        add(candidates, &joined, parts[0]);
    }
}

fn decompose_dashes(
    raw_track: &str,
    candidates: &mut Vec<(String, String)>,
    add: CandidateAdder<'_>,
) {
    const DASHES: [&str; 4] = [" - ", " – ", " — ", " // "];
    for dash in DASHES {
        let Some(idx) = raw_track.find(dash) else {
            continue;
        };
        if idx == 0 {
            continue;
        }
        let left = strip_title_extras(&raw_track[..idx], false);
        let right = strip_title_extras(&raw_track[idx + dash.len()..], false);
        if !left.trim().is_empty() && !right.trim().is_empty() {
            add(candidates, &right, &left);
            add(candidates, &left, &right);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_order_handles_null_legacy_and_custom() {
        assert_eq!(parse_provider_order(None), vec![0, 1, 2, 3, 4, 5]);
        assert_eq!(
            parse_provider_order(Some(LEGACY_ORDER_1)),
            vec![0, 1, 2, 3, 4, 5]
        );
        assert_eq!(
            normalize_provider_order(Some("QQ Music, LRCLIB, unknown, QQ Music")),
            vec![
                "QQ Music",
                "LRCLIB",
                "AMLL TTML DB",
                "NetEase",
                "Kugou",
                "lrc mux"
            ]
        );
    }

    #[test]
    fn search_candidates_decompose_pipe_and_dash() {
        let cands = generate_search_candidates("Artist | Track Name (Official Video)", "YouTube");
        assert!(
            cands
                .iter()
                .any(|(t, a)| t == "Track Name" && a == "Artist")
        );
        assert!(
            cands
                .iter()
                .any(|(t, a)| t == "Artist" && a == "Track Name")
        );
        assert!(
            cands
                .iter()
                .any(|(t, a)| t == "Artist | Track Name" && a.is_empty())
        );
    }
}
