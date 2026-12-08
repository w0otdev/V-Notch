//! SMTC session scoring, switch arbitration, timeline advance tracking, and audio volume scoring.

use crate::lyrics::BoundedLruCache;

const TICKS_PER_MS: i64 = 10_000;
const MIN_ADVANCE_SAMPLE_INTERVAL_TICKS: i64 = 350 * TICKS_PER_MS;
const MAX_PLAYING_STATE_ENTRIES: usize = 256;

/// Inputs for deterministic SMTC candidate session scoring (`SessionScorer.Score`).
#[allow(
    clippy::struct_excessive_bools,
    reason = "Scorer input mirrors independent SMTC session eligibility flags"
)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SessionScoreInputs {
    /// Track title is non-empty.
    pub has_title: bool,
    /// Artist is non-empty.
    pub has_artist: bool,
    /// Thumbnail exists.
    pub has_thumbnail: bool,
    /// Artist is not a generic platform name.
    pub artist_is_non_generic: bool,
    /// Session belongs to Spotify.
    pub is_spotify: bool,
    /// Session belongs to a dedicated music app.
    pub is_music: bool,
    /// Session belongs to `YouTube`.
    pub is_youtube: bool,
    /// Session belongs to a generic browser.
    pub is_browser: bool,
    /// Windows reports this as the current SMTC session.
    pub is_os_current: bool,
    /// A dedicated music app is currently playing.
    pub dedicated_music_app_playing: bool,
    /// Session playback status is actively playing.
    pub is_active: bool,
    /// Seconds since playback started (`None` if unknown).
    pub play_start_age_seconds: Option<f64>,
    /// Seconds since latest playing observation (`None` if unknown).
    pub latest_playing_age_seconds: Option<f64>,
    /// Seconds spent idle since last playing (`None` if unknown).
    pub last_playing_idle_seconds: Option<f64>,
    /// Age of last timeline update in seconds (`None` if unknown).
    pub timeline_age_seconds: Option<f64>,
    /// Bonus for actively advancing timeline.
    pub timeline_boost: bool,
    /// Penalty for stalled timeline.
    pub timeline_penalty: bool,
}

/// Computes deterministic SMTC candidate priority score (`SessionScorer.cpp`).
#[must_use]
pub fn score_session(x: &SessionScoreInputs) -> i32 {
    let metadata = score_metadata_tier(x);
    let source_kind = if x.is_spotify || x.is_music {
        400
    } else if x.is_youtube {
        350
    } else if x.is_browser {
        100
    } else {
        0
    };
    let mut os_and_active = 0i32;
    if x.is_os_current {
        os_and_active += if x.dedicated_music_app_playing {
            200
        } else {
            1000
        };
    }
    if x.is_active {
        os_and_active += 500;
        if x.is_os_current && !(x.is_browser || x.is_youtube) {
            os_and_active += 1000;
        }
    }
    let time_decay = compute_session_time_decay(x);
    let timeline_mod = if x.timeline_boost {
        3000
    } else if x.timeline_penalty {
        -3000
    } else {
        0
    };
    metadata + source_kind + os_and_active + time_decay + timeline_mod
}

const fn score_metadata_tier(x: &SessionScoreInputs) -> i32 {
    if !x.has_title {
        return 0;
    }
    let mut metadata = 1550;
    if x.has_artist {
        metadata += 20;
    }
    if x.has_thumbnail {
        metadata += 10;
    }
    if x.artist_is_non_generic {
        metadata += 200;
    }
    metadata
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "Decay terms are clamped non-negative within [0, 2600]"
)]
fn compute_session_time_decay(x: &SessionScoreInputs) -> i32 {
    let mut time_decay = 0i32;
    if let Some(age) = x.play_start_age_seconds
        && (0.0..45.0).contains(&age)
    {
        time_decay += (2600.0 - age * 45.0).max(0.0) as i32;
    }
    if let Some(age) = x.latest_playing_age_seconds
        && (0.0..30.0).contains(&age)
    {
        time_decay += (2200.0 - age * 60.0).max(0.0) as i32;
    }
    if let Some(idle) = x.last_playing_idle_seconds
        && idle < 30.0
    {
        time_decay += ((30.0 - idle) * 10.0) as i32;
    }
    if let Some(age) = x.timeline_age_seconds
        && (0.0..20.0).contains(&age)
    {
        time_decay += (200.0 - age * 8.0).max(0.0) as i32;
    }
    time_decay
}

/// Inputs for `should_hold_current_session`.
#[allow(
    clippy::struct_excessive_bools,
    reason = "Arbiter input mirrors independent current/best session switch guards"
)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SessionSwitchInputs {
    /// Current pinned/active session is Spotify or dedicated music app.
    pub current_is_premium: bool,
    /// Best candidate is OS-current session.
    pub best_is_os_current: bool,
    /// Best candidate started playing very recently.
    pub best_is_recent_latest_playback: bool,
    /// Current session is still actively playing.
    pub current_still_playing: bool,
    /// Best candidate has a fresh advancing timeline.
    pub best_has_fresh_timeline: bool,
    /// Elapsed seconds while candidate has been beating current session.
    pub pending_elapsed_seconds: f64,
}

/// Returns switch hold duration in seconds (`4.0` for premium sources, `1.5` otherwise).
#[must_use]
pub const fn session_switch_hold_seconds(current_is_premium: bool) -> f64 {
    if current_is_premium { 4.0 } else { 1.5 }
}

/// Returns `true` when switching away from the current session should wait for hysteresis.
#[must_use]
pub fn should_hold_current_session(inputs: &SessionSwitchInputs) -> bool {
    let hold_sec = session_switch_hold_seconds(inputs.current_is_premium);
    !inputs.best_is_recent_latest_playback
        && !inputs.best_is_os_current
        && !inputs.best_has_fresh_timeline
        && inputs.current_still_playing
        && inputs.pending_elapsed_seconds < hold_sec
}

/// Timeline advance classification returned by [`TimelineAdvanceTracker`].
#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimelineAdvanceResult {
    /// Insufficient elapsed interval or first sample.
    Indeterminate = 0,
    /// Timeline advanced at >= 40% of real wall time.
    Advanced = 1,
    /// Timeline did not advance over the elapsed interval.
    Stalled = 2,
}

/// Per-session timeline advance state (`VnTimelineAdvanceState`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TimelineAdvanceState {
    /// Last sampled position in ticks.
    pub last_timeline_position_ticks: i64,
    /// UTC ticks of last sample.
    pub last_timeline_sample_utc_ticks: i64,
    /// UTC ticks when timeline last visibly advanced.
    pub last_position_advance_utc_ticks: i64,
    /// Whether `last_timeline_position_ticks` is populated.
    pub has_timeline_position: bool,
    /// Whether `last_timeline_sample_utc_ticks` is populated.
    pub has_timeline_sample: bool,
    /// Whether `last_position_advance_utc_ticks` is populated.
    pub has_position_advance: bool,
}

impl TimelineAdvanceState {
    /// Records a timeline position sample and returns whether playback advanced (`MediaSessionState`).
    pub fn record_position(
        &mut self,
        position_ticks: i64,
        now_utc_ticks: i64,
    ) -> TimelineAdvanceResult {
        if !self.has_timeline_sample || !self.has_timeline_position {
            self.last_timeline_position_ticks = position_ticks;
            self.last_timeline_sample_utc_ticks = now_utc_ticks;
            self.has_timeline_position = true;
            self.has_timeline_sample = true;
            return TimelineAdvanceResult::Indeterminate;
        }
        let elapsed_ticks = now_utc_ticks - self.last_timeline_sample_utc_ticks;
        if elapsed_ticks < MIN_ADVANCE_SAMPLE_INTERVAL_TICKS {
            return TimelineAdvanceResult::Indeterminate;
        }
        let delta_ticks = position_ticks - self.last_timeline_position_ticks;
        self.last_timeline_position_ticks = position_ticks;
        self.last_timeline_sample_utc_ticks = now_utc_ticks;

        #[allow(
            clippy::cast_precision_loss,
            clippy::cast_possible_truncation,
            reason = "Elapsed tick interval is positive and fits cleanly in f64/i64"
        )]
        let threshold = (elapsed_ticks as f64 * 0.4) as i64;
        if delta_ticks >= threshold {
            self.last_position_advance_utc_ticks = now_utc_ticks;
            self.has_position_advance = true;
            TimelineAdvanceResult::Advanced
        } else {
            TimelineAdvanceResult::Stalled
        }
    }

    /// Returns `true` if the session advanced within `window_ticks` of `now_utc_ticks`.
    #[must_use]
    pub const fn is_recently_advancing(&self, now_utc_ticks: i64, window_ticks: i64) -> bool {
        if !self.has_position_advance {
            return false;
        }
        let age_ticks = now_utc_ticks - self.last_position_advance_utc_ticks;
        age_ticks >= 0 && age_ticks <= window_ticks
    }
}

/// Bounded session-state store tracking per-session playing flags and timeline advance states (`<= 256`).
pub struct MediaSessionStateStore {
    playing: BoundedLruCache<String, bool>,
    timelines: BoundedLruCache<String, TimelineAdvanceState>,
}

impl Default for MediaSessionStateStore {
    fn default() -> Self {
        Self::new()
    }
}

impl MediaSessionStateStore {
    /// Creates an empty session state store capped at `256` entries.
    #[must_use]
    pub fn new() -> Self {
        Self {
            playing: BoundedLruCache::new(MAX_PLAYING_STATE_ENTRIES),
            timelines: BoundedLruCache::new(MAX_PLAYING_STATE_ENTRIES),
        }
    }

    /// Updates playing state for `session_key`.
    pub fn set_playing_state(&mut self, session_key: &str, is_playing: bool) {
        self.playing.insert(session_key.to_owned(), is_playing);
    }

    /// Records a timeline sample for `session_key`.
    pub fn record_timeline_position(
        &mut self,
        session_key: &str,
        position_ticks: i64,
        now_utc_ticks: i64,
    ) -> TimelineAdvanceResult {
        let mut st = self
            .timelines
            .get(&session_key.to_owned())
            .copied()
            .unwrap_or_default();
        let res = st.record_position(position_ticks, now_utc_ticks);
        self.timelines.insert(session_key.to_owned(), st);
        res
    }

    /// Returns `true` if `session_key` recently advanced within `window_ticks`.
    pub fn is_recently_advancing(
        &mut self,
        session_key: &str,
        now_utc_ticks: i64,
        window_ticks: i64,
    ) -> bool {
        self.timelines
            .get(&session_key.to_owned())
            .is_some_and(|st| st.is_recently_advancing(now_utc_ticks, window_ticks))
    }
}

const PROCESS_ALIASES: [(&str, &str); 20] = [
    ("spotify", "Spotify"),
    ("msedge", "msedge"),
    ("edge", "msedge"),
    ("chrome", "chrome"),
    ("chromium", "chromium"),
    ("firefox", "firefox"),
    ("opera", "opera"),
    ("brave", "brave"),
    ("vivaldi", "vivaldi"),
    ("coccoc", "browser"),
    ("arc", "arc"),
    ("sidekick", "sidekick"),
    ("zen", "zen"),
    ("floorp", "floorp"),
    ("librewolf", "librewolf"),
    ("waterfox", "waterfox"),
    ("mullvad", "mullvadbrowser"),
    ("thorium", "thorium"),
    ("applemusic", "AppleMusic"),
    ("apple music", "AppleMusic"),
];

/// Extracts semicolon-separated executable name candidates from an SMTC `source_app_id`.
#[must_use]
pub fn extract_process_name_candidates(source_app_id: &str) -> String {
    let trimmed = source_app_id.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let mut out = String::new();
    extract_exe_stem_candidates(source_app_id, &mut out);
    for (token, proc_name) in PROCESS_ALIASES {
        if contains_ascii_icase(source_app_id, token) {
            append_candidate(&mut out, proc_name);
        }
    }
    if out.is_empty()
        && source_app_id
            .as_bytes()
            .iter()
            .all(|&b| is_exe_name_byte(b))
    {
        append_candidate(&mut out, source_app_id);
    }
    out
}

fn extract_exe_stem_candidates(source_app_id: &str, out: &mut String) {
    let bytes = source_app_id.as_bytes();
    if bytes.len() < 4 {
        return;
    }
    for i in 0..=(bytes.len() - 4) {
        if bytes[i..i + 4].eq_ignore_ascii_case(b".exe") {
            let mut start = i;
            while start > 0 && is_exe_name_byte(bytes[start - 1]) {
                start -= 1;
            }
            if start < i {
                append_candidate(out, source_app_id[start..i].trim());
            }
        }
    }
}

fn append_candidate(out: &mut String, name: &str) {
    if name.is_empty() {
        return;
    }
    if !out.is_empty() {
        out.push(';');
    }
    out.push_str(name);
}

const fn is_exe_name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

fn contains_ascii_icase(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    let hb = haystack.as_bytes();
    let nb = needle.as_bytes();
    hb.len() >= nb.len() && hb.windows(nb.len()).any(|w| w.eq_ignore_ascii_case(nb))
}

fn contains_source_token(left: &str, right: &str) -> bool {
    let l = left.trim();
    let r = right.trim();
    if l.is_empty() || r.is_empty() {
        return false;
    }
    let lb = l.as_bytes();
    let rb = r.as_bytes();
    if lb.len() < rb.len() {
        return false;
    }
    for pos in 0..=(lb.len() - rb.len()) {
        if pos > 0 && is_exe_name_byte(lb[pos - 1]) {
            continue;
        }
        let after = pos + rb.len();
        if after < lb.len() && (is_exe_name_byte(lb[after]) || lb[after] == b'.') {
            continue;
        }
        if lb[pos..after].eq_ignore_ascii_case(rb) {
            return true;
        }
    }
    false
}

fn matches_executable(metadata: &str, candidates: &str) -> bool {
    let mb = metadata.as_bytes();
    for name in candidates.split(';') {
        if name.is_empty() {
            continue;
        }
        let nb = name.as_bytes();
        let need = nb.len() + 4;
        if mb.len() < need {
            continue;
        }
        for pos in 0..=(mb.len() - need) {
            if pos > 0 && is_exe_name_byte(mb[pos - 1]) {
                continue;
            }
            if !mb[pos..pos + nb.len()].eq_ignore_ascii_case(nb) {
                continue;
            }
            if !mb[pos + nb.len()..pos + need].eq_ignore_ascii_case(b".exe") {
                continue;
            }
            let after = pos + need;
            if after == mb.len() || !is_exe_name_byte(mb[after]) {
                return true;
            }
        }
    }
    false
}

/// Returns `true` if a WASAPI audio session's display/session/instance strings match `source_app_id`.
#[must_use]
pub fn volume_session_matches_source(
    display_name: &str,
    session_id: &str,
    instance_id: &str,
    source_app_id: &str,
) -> bool {
    if source_app_id.trim().is_empty() {
        return false;
    }
    let candidates = extract_process_name_candidates(source_app_id);
    contains_source_token(display_name, source_app_id)
        || candidates
            .split(';')
            .any(|c| contains_source_token(display_name, c))
        || contains_source_token(session_id, source_app_id)
        || contains_source_token(instance_id, source_app_id)
        || matches_executable(session_id, &candidates)
        || matches_executable(instance_id, &candidates)
}

/// Input parameters for [`compute_volume_session_score`].
#[allow(
    clippy::struct_excessive_bools,
    reason = "Volume session matching carries independent process/metadata/source/session booleans"
)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VolumeSessionScoreInput {
    /// Whether executable name matches the active media source.
    pub process_match: bool,
    /// Whether session display metadata matches the active media source.
    pub metadata_match: bool,
    /// Whether the source app is unchanged from the prior cycle.
    pub same_source: bool,
    /// Candidate audio session PID.
    pub pid: u32,
    /// Previously matched audio session PID.
    pub last_pid: u32,
    /// Whether the WASAPI session identifier matches the previous session.
    pub same_session: bool,
    /// WASAPI `AudioSessionState` (`1` = Active, `2` = Expired).
    pub state: i32,
}

/// Computes match score for an audio session volume candidate (`vn_media_session_volume_compute_score`).
#[must_use]
pub const fn compute_volume_session_score(input: &VolumeSessionScoreInput) -> f64 {
    if input.state == 2 || (!input.process_match && !input.metadata_match) {
        return -1e300;
    }
    let mut score = 0.0_f64;
    if input.process_match {
        score += 1000.0;
    }
    if input.metadata_match {
        score += 200.0;
    }
    if input.same_source {
        if input.pid != 0 && input.pid == input.last_pid {
            score += 300.0;
        }
        if input.same_session {
            score += 400.0;
        }
    }
    if input.state == 1 {
        score += 10_000.0;
    }
    score
}

/// Active `ISimpleAudioVolume` lease lifetime in milliseconds (`3000 ms`).
pub const VOLUME_LEASE_TTL_MS: u64 = 3_000;
/// Process ID lookup cache lifetime in milliseconds (`1200 ms`).
pub const PID_CACHE_TTL_MS: u64 = 1_200;
/// Volume write threshold above which a muted session is automatically unmuted (`0.001`).
pub const VOLUME_UNMUTE_THRESHOLD: f32 = 0.001;

/// Candidate WASAPI audio session metadata passed into [`MediaVolumeMatchState`].
#[derive(Debug, Clone, Copy, Default)]
pub struct VolumeCandidateSession<'a> {
    /// Owning Windows process ID.
    pub pid: u32,
    /// `AudioSessionState` (`0 = Inactive`, `1 = Active`, `2 = Expired`).
    pub state: i32,
    /// `true` for the Windows system sounds session.
    pub is_system_sounds: bool,
    /// Current peak meter level (`0.0..=1.0`, or `0.0` when unavailable).
    pub peak: f32,
    /// Session display name.
    pub display_name: &'a str,
    /// Session identifier string.
    pub session_id: &'a str,
    /// Session instance identifier string.
    pub instance_id: &'a str,
}

/// Pure safe session-matching and PID-caching state machine for `MediaSessionVolumeService`.
#[derive(Debug, Default)]
pub struct MediaVolumeMatchState {
    last_source_app_id: String,
    last_pid: u32,
    last_session_id: String,
    cached_pid_source: String,
    cached_pids_at_ms: Option<u64>,
    cached_pids: Vec<u32>,
    pid_cache_version: u64,
}

impl MediaVolumeMatchState {
    /// Clamps a raw scalar volume to `[0.0, 1.0]`, mapping `NaN` to `0.0`.
    #[must_use]
    pub const fn clamp_volume(volume: f32) -> f32 {
        if volume.is_nan() {
            0.0
        } else {
            volume.clamp(0.0, 1.0)
        }
    }

    /// Returns `true` when writing `clamped_volume` should clear an active mute state.
    #[must_use]
    pub const fn should_unmute_on_write(clamped_volume: f32, currently_muted: bool) -> bool {
        currently_muted && clamped_volume > VOLUME_UNMUTE_THRESHOLD
    }

    /// Invalidates the cached PID snapshot (called when a browser audio helper restarts).
    pub fn invalidate_pid_cache(&mut self) {
        self.cached_pids_at_ms = None;
        self.cached_pid_source.clear();
        self.pid_cache_version = self.pid_cache_version.wrapping_add(1);
    }

    /// Returns the current PID cache generation counter.
    #[must_use]
    pub const fn pid_cache_version(&self) -> u64 {
        self.pid_cache_version
    }

    /// Looks up fresh cached PIDs for `source_app_id` if within [`PID_CACHE_TTL_MS`].
    #[must_use]
    pub fn cached_pids(&self, source_app_id: &str, now_ms: u64) -> Option<&[u32]> {
        let fetched = self.cached_pids_at_ms?;
        if self.cached_pid_source.eq_ignore_ascii_case(source_app_id)
            && now_ms.saturating_sub(fetched) < PID_CACHE_TTL_MS
        {
            Some(&self.cached_pids)
        } else {
            None
        }
    }

    /// Stores resolved PIDs for `source_app_id` if no invalidation occurred in flight.
    pub fn store_pids(
        &mut self,
        expected_version_and_now: (u64, u64),
        source_app_id: &str,
        pids: &[u32],
    ) {
        if self.pid_cache_version == expected_version_and_now.0 {
            source_app_id.clone_into(&mut self.cached_pid_source);
            self.cached_pids.clear();
            self.cached_pids.extend_from_slice(pids);
            self.cached_pids_at_ms = Some(expected_version_and_now.1);
        }
    }

    /// Scores one candidate WASAPI session against `source_app_id` and `candidate_pids`.
    #[must_use]
    pub fn score_candidate(
        &self,
        cand: &VolumeCandidateSession<'_>,
        source_app_id: &str,
        candidate_pids: &[u32],
    ) -> Option<f64> {
        if cand.is_system_sounds || cand.state == 2 {
            return None;
        }
        let process_match = candidate_pids.contains(&cand.pid);
        let metadata_match = volume_session_matches_source(
            cand.display_name,
            cand.session_id,
            cand.instance_id,
            source_app_id,
        );
        if !process_match && !metadata_match {
            return None;
        }
        let base = compute_volume_session_score(&VolumeSessionScoreInput {
            process_match,
            metadata_match,
            same_source: source_app_id.eq_ignore_ascii_case(&self.last_source_app_id),
            pid: cand.pid,
            last_pid: self.last_pid,
            same_session: cand.session_id.eq_ignore_ascii_case(&self.last_session_id),
            state: cand.state,
        });
        let peak = if cand.peak.is_finite() {
            f64::from(cand.peak.clamp(0.0, 1.0)) * 100.0
        } else {
            0.0
        };
        Some(base + peak)
    }

    /// Selects the highest-scoring candidate session index and updates sticky match state.
    pub fn select_best_index(
        &mut self,
        sessions: &[VolumeCandidateSession<'_>],
        source_app_id: &str,
        candidate_pids: &[u32],
    ) -> Option<usize> {
        if source_app_id.trim().is_empty() {
            return None;
        }
        let mut best_idx = None;
        let mut best_score = f64::NEG_INFINITY;
        for (idx, sess) in sessions.iter().enumerate() {
            if let Some(score) = self.score_candidate(sess, source_app_id, candidate_pids)
                && score > best_score
            {
                best_score = score;
                best_idx = Some(idx);
            }
        }
        if let Some(idx) = best_idx {
            let chosen = &sessions[idx];
            source_app_id.clone_into(&mut self.last_source_app_id);
            self.last_pid = chosen.pid;
            chosen.session_id.clone_into(&mut self.last_session_id);
        }
        best_idx
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn session_scorer_and_volume_match_contract() {
        let score = score_session(&SessionScoreInputs {
            has_title: true,
            has_artist: true,
            has_thumbnail: true,
            artist_is_non_generic: true,
            is_spotify: true,
            is_os_current: true,
            is_active: true,
            play_start_age_seconds: Some(0.0),
            latest_playing_age_seconds: Some(0.0),
            last_playing_idle_seconds: Some(0.0),
            timeline_age_seconds: Some(0.0),
            timeline_boost: true,
            ..SessionScoreInputs::default()
        });
        assert_eq!(score, 12980);

        assert_eq!(
            compute_volume_session_score(&VolumeSessionScoreInput {
                process_match: true,
                metadata_match: false,
                same_source: true,
                pid: 100,
                last_pid: 100,
                same_session: true,
                state: 1,
            }),
            11700.0
        );
        assert!(volume_session_matches_source(
            "Spotify",
            "sess",
            "inst",
            "Spotify.exe"
        ));
    }

    #[test]
    fn volume_match_state_handles_sticky_active_and_unmute_rules() {
        let mut st = MediaVolumeMatchState::default();
        let s_a = VolumeCandidateSession {
            pid: 11,
            state: 1,
            peak: 0.9,
            session_id: "first",
            ..VolumeCandidateSession::default()
        };
        let s_b = VolumeCandidateSession {
            pid: 11,
            state: 1,
            peak: 0.1,
            session_id: "second",
            ..VolumeCandidateSession::default()
        };
        assert_eq!(st.select_best_index(&[s_a, s_b], "fixture.exe", &[11]), Some(0));
        let swapped_peaks = [
            VolumeCandidateSession { peak: 0.0, ..s_a },
            VolumeCandidateSession { peak: 1.0, ..s_b },
        ];
        assert_eq!(st.select_best_index(&swapped_peaks, "fixture.exe", &[11]), Some(0));
        assert!(!MediaVolumeMatchState::should_unmute_on_write(0.001, true));
        assert!(MediaVolumeMatchState::should_unmute_on_write(0.002, true));
        assert!((MediaVolumeMatchState::clamp_volume(2.5) - 1.0).abs() < 1e-6);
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
        fn session_scorer_and_arbiter_are_deterministic(
            has_title in any::<bool>(),
            is_spotify in any::<bool>(),
            is_active in any::<bool>(),
            age in -10.0f64..100.0f64,
        ) {
            let inp = SessionScoreInputs {
                has_title,
                is_spotify,
                is_active,
                play_start_age_seconds: Some(age),
                ..SessionScoreInputs::default()
            };
            let s1 = score_session(&inp);
            let s2 = score_session(&inp);
            prop_assert_eq!(s1, s2);
        }
    }
}
