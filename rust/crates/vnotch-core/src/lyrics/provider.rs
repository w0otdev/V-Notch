//! Lyrics provider ordering, sync-tier classification, parallel race arbiter, and search candidate generation.

use super::matching::{clean_artist_span, is_generic_platform_name, strip_title_extras};
use super::parser::ParsedLyrics;

/// Total number of supported lyrics providers.
pub const LYRICS_PROVIDER_COUNT: usize = 17;

/// Supported lyrics providers ordered by default preference.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LyricsProvider {
    /// `BiniLyrics` (`lyrics-api.binimum.org` / `lrc.red` TTML).
    BiniLyrics = 0,
    /// `BetterLyrics` (`lyrics-api.boidu.dev` TTML/JSON).
    BetterLyrics = 1,
    /// `BetterLyrics Portato` (`lyrics-api.boidu.dev/qq` word-timed QRC/JSON).
    BetterLyricsPortato = 2,
    /// `PaxSenix` (`lyrics.paxsenix.org` Apple Music TTML/v2).
    PaxSenix = 3,
    /// `PaxSenix: Spotify` (`lyrics.paxsenix.org/spotify`).
    PaxSenixSpotify = 4,
    /// `PaxSenix: Musixmatch` (`lyrics.paxsenix.org/musixmatch`).
    PaxSenixMusixmatch = 5,
    /// `LyricsPlus` (`KPoe` / `YouLy+` v2 word/line JSON).
    LyricsPlus = 6,
    /// `SimpMusic` (`api-lyrics.simpmusic.org` `richSync` / LRC).
    SimpMusic = 7,
    /// `Unison` (`unison.boidu.dev` community word/line lyrics).
    Unison = 8,
    /// `YouTube captions` (`InnerTube` `TimedText` / `JSON3`).
    YouTubeCaptions = 9,
    /// `YouTube Music` (`InnerTube` `MPLYt` `timedLyricsData`).
    YouTubeMusic = 10,
    /// `Megalobiz` (`megalobiz.com` LRC scraper).
    Megalobiz = 11,
    /// `KuGou` (`lyrics.kugou.com` word-timed KRC / LRC).
    KuGou = 12,
    /// `LRCLIB` (`lrclib.net` synced LRC).
    Lrclib = 13,
    /// `Musixmatch` (`apic-desktop.musixmatch.com` `RichSync` / LRC).
    Musixmatch = 14,
    /// `Genius` (`genius.com` plain-text fallback).
    Genius = 15,
    /// `Qobuzify` (`api.qobuzify.app` syllable-timed JSON).
    Qobuzify = 16,
}

impl LyricsProvider {
    /// Canonical display strings ordered by default priority.
    pub const NAMES: [&'static str; LYRICS_PROVIDER_COUNT] = [
        "BiniLyrics",
        "BetterLyrics",
        "BetterLyrics Portato",
        "PaxSenix",
        "PaxSenix: Spotify",
        "PaxSenix: Musixmatch",
        "LyricsPlus",
        "SimpMusic",
        "Unison",
        "YouTube captions",
        "YouTube Music",
        "Megalobiz",
        "KuGou",
        "LRCLIB",
        "Musixmatch",
        "Genius",
        "Qobuzify",
    ];

    /// Converts a raw provider index (`0..17`) into [`LyricsProvider`].
    #[must_use]
    pub const fn from_index(idx: u8) -> Option<Self> {
        match idx {
            0 => Some(Self::BiniLyrics),
            1 => Some(Self::BetterLyrics),
            2 => Some(Self::BetterLyricsPortato),
            3 => Some(Self::PaxSenix),
            4 => Some(Self::PaxSenixSpotify),
            5 => Some(Self::PaxSenixMusixmatch),
            6 => Some(Self::LyricsPlus),
            7 => Some(Self::SimpMusic),
            8 => Some(Self::Unison),
            9 => Some(Self::YouTubeCaptions),
            10 => Some(Self::YouTubeMusic),
            11 => Some(Self::Megalobiz),
            12 => Some(Self::KuGou),
            13 => Some(Self::Lrclib),
            14 => Some(Self::Musixmatch),
            15 => Some(Self::Genius),
            16 => Some(Self::Qobuzify),
            _ => None,
        }
    }

    /// Display name for this provider.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        Self::NAMES[self as usize]
    }

    /// Returns `true` when this provider's primary catalog supplies word/syllable timing.
    #[must_use]
    pub const fn is_word_capable(self) -> bool {
        matches!(
            self,
            Self::BiniLyrics
                | Self::BetterLyrics
                | Self::BetterLyricsPortato
                | Self::PaxSenix
                | Self::PaxSenixSpotify
                | Self::PaxSenixMusixmatch
                | Self::LyricsPlus
                | Self::SimpMusic
                | Self::Unison
                | Self::KuGou
                | Self::Musixmatch
                | Self::Qobuzify
        )
    }

    /// Returns `true` when this provider supplies real timestamped line or word synchronization.
    #[must_use]
    pub const fn is_synced_capable(self) -> bool {
        !matches!(self, Self::Genius)
    }
}

/// Synchronization granularity tier ordered strictly `Plain < Line < Word < Syllable`.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LyricsSyncTier {
    /// Untimed plain lyrics paced across track duration (`Genius` fallback).
    Plain = 0,
    /// Line-by-line timestamped synchronization.
    Line = 1,
    /// Word-by-word karaoke synchronization.
    Word = 2,
    /// Syllable-level karaoke synchronization.
    Syllable = 3,
}

/// Classifies parsed lyrics into [`LyricsSyncTier`] (`Syllable > Word > Line > Plain`), or `None` if empty.
#[must_use]
pub fn classify_sync_tier(
    lyrics: &ParsedLyrics,
    is_plain_fallback: bool,
) -> Option<LyricsSyncTier> {
    if lyrics.lines.is_empty() {
        return None;
    }
    if lyrics.lines.iter().any(|l| l.word_count > 0) {
        if lyrics.lines.iter().any(|line| {
            let text = lyrics.line_text(line);
            lyrics.line_words(line).windows(2).any(|spans| {
                let end = spans[0].utf8_offset.saturating_add(spans[0].utf8_len) as usize;
                let start = spans[1].utf8_offset as usize;
                end == start
                    && text
                        .get(..end)
                        .and_then(|s| s.chars().next_back())
                        .is_some_and(char::is_alphanumeric)
                    && text
                        .get(start..)
                        .and_then(|s| s.chars().next())
                        .is_some_and(char::is_alphanumeric)
            })
        }) {
            return Some(LyricsSyncTier::Syllable);
        }
        return Some(LyricsSyncTier::Word);
    }
    if is_plain_fallback {
        Some(LyricsSyncTier::Plain)
    } else {
        Some(LyricsSyncTier::Line)
    }
}

/// Deterministic race arbiter prioritizing `Syllable > Word > Line > Plain`, breaking ties by user rank order.
#[derive(Debug)]
pub struct LyricsRaceArbiter<T> {
    providers: Vec<LyricsProvider>,
    completed_mask: u32,
    best: Option<(usize, LyricsSyncTier, T)>,
}

impl<T> LyricsRaceArbiter<T> {
    /// Creates an arbiter for the ordered provider indices in `order`.
    #[must_use]
    pub fn new(order: &[u8]) -> Self {
        let providers = order
            .iter()
            .take(LYRICS_PROVIDER_COUNT)
            .filter_map(|&idx| LyricsProvider::from_index(idx))
            .collect();
        Self {
            providers,
            completed_mask: 0,
            best: None,
        }
    }

    /// Number of providers tracked by this race.
    #[must_use]
    pub fn len(&self) -> usize {
        self.providers.len()
    }

    /// Returns `true` if no providers are tracked.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.providers.is_empty()
    }

    /// Records completion of `rank_pos`, returning `true` when `hit` became the new best candidate.
    pub fn record_outcome(&mut self, rank_pos: usize, hit: Option<(LyricsSyncTier, T)>) -> bool {
        if rank_pos >= self.providers.len() {
            return false;
        }
        self.completed_mask |= 1u32 << rank_pos;
        let Some((tier, val)) = hit else {
            return false;
        };
        let replaces = self.best.as_ref().is_none_or(|&(best_pos, best_tier, _)| {
            tier > best_tier || (tier == best_tier && rank_pos < best_pos)
        });
        if replaces {
            self.best = Some((rank_pos, tier, val));
        }
        replaces
    }

    /// Returns a reference to the current best `(tier, value)`.
    #[must_use]
    pub fn best_ref(&self) -> Option<(LyricsSyncTier, &T)> {
        self.best.as_ref().map(|&(_, tier, ref val)| (tier, val))
    }

    /// Returns `true` if a word- or syllable-synced hit has already been recorded.
    #[must_use]
    pub fn has_word_hit(&self) -> bool {
        self.best
            .as_ref()
            .is_some_and(|&(_, tier, _)| tier >= LyricsSyncTier::Word)
    }

    /// Returns `true` if a syllable-synced hit has already been recorded.
    #[must_use]
    pub fn has_syllable_hit(&self) -> bool {
        self.best
            .as_ref()
            .is_some_and(|&(_, tier, _)| tier == LyricsSyncTier::Syllable)
    }

    /// Returns `true` when a word or syllable hit awaits remaining karaoke providers.
    #[must_use]
    pub fn should_arm_word_grace(&self) -> bool {
        self.has_word_hit() && !self.can_finalize_now(false)
    }

    /// Returns `true` when the optimal winner is settled and remaining in-flight tasks can be aborted.
    #[must_use]
    pub fn can_finalize_now(&self, word_grace_elapsed: bool) -> bool {
        let total = self.providers.len();
        if total == 0 || self.all_completed(total) {
            return true;
        }
        let Some(&(best_pos, best_tier, _)) = self.best.as_ref() else {
            return false;
        };
        match best_tier {
            LyricsSyncTier::Syllable => {
                word_grace_elapsed
                    || !self.any_pending_in(0..best_pos, LyricsProvider::is_word_capable)
            }
            LyricsSyncTier::Word => {
                word_grace_elapsed
                    || !self.any_pending_in(0..total, LyricsProvider::is_word_capable)
            }
            LyricsSyncTier::Line => {
                !self.any_pending_in(0..total, LyricsProvider::is_word_capable)
                    && !self.any_pending_in(0..best_pos, LyricsProvider::is_synced_capable)
            }
            LyricsSyncTier::Plain => false,
        }
    }

    /// Consumes the arbiter and returns the winning `(tier, value)`.
    #[must_use]
    pub fn into_best(self) -> Option<(LyricsSyncTier, T)> {
        self.best.map(|(_, tier, val)| (tier, val))
    }

    fn all_completed(&self, total: usize) -> bool {
        let full_mask = (1u32 << total) - 1;
        (self.completed_mask & full_mask) == full_mask
    }

    fn any_pending_in(
        &self,
        range: std::ops::Range<usize>,
        pred: fn(LyricsProvider) -> bool,
    ) -> bool {
        for pos in range {
            if (self.completed_mask & (1u32 << pos)) == 0 && pred(self.providers[pos]) {
                return true;
            }
        }
        false
    }
}

const LEGACY_ORDER_1: &str = "LRCLIB,NetEase,lrc mux";
const LEGACY_ORDER_2: &str = "NetEase,Kugou,QQ Music,LRCLIB,lrc mux";
const LEGACY_ORDER_3: &str = "AMLL TTML DB,NetEase,Kugou,QQ Music,LRCLIB,lrc mux";

fn default_provider_indices() -> Vec<u8> {
    #[allow(
        clippy::cast_possible_truncation,
        reason = "LYRICS_PROVIDER_COUNT is 17"
    )]
    let count = LYRICS_PROVIDER_COUNT as u8;
    (0..count).collect()
}

/// Parses a comma-separated lyrics provider preference string into 17 deduplicated provider indices (`0..17`).
#[must_use]
pub fn parse_provider_order(raw: Option<&str>) -> Vec<u8> {
    let Some(input) = raw else {
        return default_provider_indices();
    };
    if matches!(input, LEGACY_ORDER_1 | LEGACY_ORDER_2 | LEGACY_ORDER_3) {
        return default_provider_indices();
    }
    let mut seen_mask = 0u32;
    let mut order = Vec::with_capacity(LYRICS_PROVIDER_COUNT);
    if !input.is_empty() {
        for raw_token in input.split(',') {
            if let Some(idx) = match_provider_token(raw_token.trim()) {
                let bit = 1u32 << idx;
                if (seen_mask & bit) == 0 {
                    seen_mask |= bit;
                    order.push(idx);
                }
            }
        }
    }
    append_missing_providers(seen_mask, &mut order);
    order
}

fn match_provider_token(token: &str) -> Option<u8> {
    if token == "Kugou" {
        return Some(LyricsProvider::KuGou as u8);
    }
    LyricsProvider::NAMES
        .iter()
        .enumerate()
        .find(|&(_, &name)| name == token)
        .and_then(|(idx, _)| u8::try_from(idx).ok())
}

fn append_missing_providers(seen_mask: u32, order: &mut Vec<u8>) {
    #[allow(
        clippy::cast_possible_truncation,
        reason = "LYRICS_PROVIDER_COUNT is 17"
    )]
    let count = LYRICS_PROVIDER_COUNT as u8;
    for idx in 0..count {
        if (seen_mask & (1u32 << idx)) == 0 {
            order.push(idx);
        }
    }
}

/// Normalizes a provider preference string into ordered provider display names.
#[must_use]
pub fn normalize_provider_order(raw: Option<&str>) -> Vec<&'static str> {
    parse_provider_order(raw)
        .into_iter()
        .map(|idx| LyricsProvider::NAMES[usize::from(idx)])
        .collect()
}

/// Generates deduplicated `(track, artist)` search candidates for catalog queries.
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
        let def: Vec<u8> = (0..17).collect();
        assert_eq!(parse_provider_order(None), def);
        assert_eq!(parse_provider_order(Some(LEGACY_ORDER_1)), def);
        assert_eq!(parse_provider_order(Some(LEGACY_ORDER_2)), def);
        assert_eq!(parse_provider_order(Some(LEGACY_ORDER_3)), def);
        let norm = normalize_provider_order(Some("LyricsPlus, LRCLIB, unknown, Kugou, LRCLIB"));
        assert_eq!(norm[0], "LyricsPlus");
        assert_eq!(norm[1], "LRCLIB");
        assert_eq!(norm[2], "KuGou");
        assert_eq!(norm[3], "BiniLyrics");
        assert_eq!(norm.len(), 17);
        assert_eq!(norm.last(), Some(&"Qobuzify"));
    }

    #[test]
    fn qobuzify_preserves_existing_indices_and_can_be_prioritized() {
        assert_eq!(LyricsProvider::from_index(15), Some(LyricsProvider::Genius));
        assert_eq!(
            LyricsProvider::from_index(16),
            Some(LyricsProvider::Qobuzify)
        );
        assert_eq!(LyricsProvider::from_index(17), None);
        assert!(LyricsProvider::Qobuzify.is_word_capable());
        let normalized = normalize_provider_order(Some("Qobuzify,LRCLIB,Qobuzify"));
        assert_eq!(&normalized[..3], &["Qobuzify", "LRCLIB", "BiniLyrics"]);
        assert_eq!(normalized.len(), 17);
        let old_order = LyricsProvider::NAMES[..16].join(",");
        assert_eq!(
            normalize_provider_order(Some(&old_order)),
            LyricsProvider::NAMES
        );
    }

    #[test]
    fn race_arbiter_waits_for_qobuzify_word_timing_before_accepting_line_fallback() {
        let mut arb =
            LyricsRaceArbiter::new(&[LyricsProvider::Lrclib as u8, LyricsProvider::Qobuzify as u8]);
        assert!(arb.record_outcome(0, Some((LyricsSyncTier::Line, "lrclib"))));
        assert!(!arb.can_finalize_now(false));
        assert!(arb.record_outcome(1, Some((LyricsSyncTier::Syllable, "qobuzify"))));
        assert!(arb.can_finalize_now(false));
        assert_eq!(
            arb.into_best(),
            Some((LyricsSyncTier::Syllable, "qobuzify"))
        );
    }

    #[test]
    fn race_arbiter_prefers_word_over_higher_ranked_line_and_breaks_ties_by_rank() {
        let order: Vec<u8> = (0..17).collect();
        let mut arb = LyricsRaceArbiter::new(&order);
        assert!(arb.record_outcome(13, Some((LyricsSyncTier::Line, "lrclib-line"))));
        assert!(!arb.can_finalize_now(false));
        assert!(arb.record_outcome(6, Some((LyricsSyncTier::Word, "lyricsplus-word"))));
        assert!(arb.should_arm_word_grace());
        assert!(!arb.can_finalize_now(false));
        assert!(arb.can_finalize_now(true));
        assert!(arb.record_outcome(1, Some((LyricsSyncTier::Word, "betterlyrics-word"))));
        assert!(!arb.record_outcome(0, None));
        for pos in 2..order.len() {
            if pos != 6 {
                assert!(!arb.record_outcome(pos, None));
            }
        }
        assert!(arb.can_finalize_now(false));
        assert_eq!(
            arb.into_best(),
            Some((LyricsSyncTier::Word, "betterlyrics-word"))
        );
    }

    #[test]
    fn race_arbiter_falls_back_to_highest_ranked_line_when_word_providers_miss() {
        let order = vec![
            LyricsProvider::BiniLyrics as u8,
            LyricsProvider::YouTubeMusic as u8,
            LyricsProvider::Lrclib as u8,
            LyricsProvider::Genius as u8,
        ];
        let mut arb = LyricsRaceArbiter::new(&order);
        assert!(arb.record_outcome(2, Some((LyricsSyncTier::Line, "lrclib"))));
        assert!(!arb.can_finalize_now(false));
        assert!(arb.record_outcome(1, Some((LyricsSyncTier::Line, "ytm"))));
        assert!(!arb.record_outcome(0, None));
        // Word provider (0) missed and rank 1 Line beat rank 2 Line -> finalizes without waiting for Genius (3)!
        assert!(arb.can_finalize_now(false));
        assert_eq!(arb.into_best(), Some((LyricsSyncTier::Line, "ytm")));
    }

    #[test]
    fn race_arbiter_arms_grace_for_word_and_upgrades_to_syllable_before_grace_elapses() {
        let mut arb = LyricsRaceArbiter::new(&[
            LyricsProvider::BetterLyrics as u8,
            LyricsProvider::Qobuzify as u8,
        ]);
        assert!(arb.record_outcome(0, Some((LyricsSyncTier::Word, "word"))));
        assert!(arb.has_word_hit());
        assert!(!arb.has_syllable_hit());
        assert!(arb.should_arm_word_grace());
        assert!(!arb.can_finalize_now(false));
        assert!(arb.can_finalize_now(true));
        assert!(arb.record_outcome(1, Some((LyricsSyncTier::Syllable, "syllable"))));
        assert!(arb.has_syllable_hit());
        assert!(arb.can_finalize_now(false));
        assert_eq!(
            arb.into_best(),
            Some((LyricsSyncTier::Syllable, "syllable"))
        );
    }

    #[test]
    fn race_arbiter_breaks_syllable_ties_by_provider_order_and_falls_back_to_words() {
        let order = [
            LyricsProvider::BiniLyrics as u8,
            LyricsProvider::Qobuzify as u8,
        ];
        let mut arb = LyricsRaceArbiter::new(&order);
        assert!(arb.record_outcome(1, Some((LyricsSyncTier::Syllable, "second"))));
        assert!(arb.should_arm_word_grace());
        assert!(!arb.can_finalize_now(false));
        assert!(arb.can_finalize_now(true));
        assert!(arb.record_outcome(0, Some((LyricsSyncTier::Syllable, "first"))));
        assert_eq!(arb.into_best(), Some((LyricsSyncTier::Syllable, "first")));

        let mut fallback = LyricsRaceArbiter::new(&order);
        assert!(fallback.record_outcome(0, Some((LyricsSyncTier::Word, "word"))));
        assert!(!fallback.record_outcome(1, None));
        assert!(fallback.can_finalize_now(false));
        assert_eq!(fallback.into_best(), Some((LyricsSyncTier::Word, "word")));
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
    }
}
