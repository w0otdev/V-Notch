//! Differential integration tests validating `vnotch-core::{lyrics, media}` against all 5 M10 golden datasets.
#![forbid(unsafe_code)]

use serde_json::Value;
use vnotch_core::foundation::catalog_match::{
    FormatSpotifyArtistsInput, media_metadata_format_spotify_artists,
};
use vnotch_core::lyrics::{
    LyricFormatKind, LyricsProvider, apply_brightness_bgra, decode_krc_to_utf8,
    lyrics_normalize_for_matching, parse_lrc_mux_response, parse_lyrics, parse_provider_order,
    strip_title_extras,
};
use vnotch_core::media::artwork::{
    ArtworkBoundsInput, compute_square_crop_metrics, detect_content_bounds,
};
use vnotch_core::media::platform::{
    MediaPlatform, detect_from_app_id, extract_title_from_window, is_browser_app,
    parse_soundcloud_title, parse_spotify_window_title,
};
use vnotch_core::media::policy::{
    CarryYouTubeSourceInput, SessionGapEvalInput, YouTubeAdEvalInputs, YouTubeJunkEvalInput,
    eval_likely_youtube_ad, eval_transient_session_gap, eval_youtube_junk_metadata,
    get_awaiting_metadata_poll_interval_ticks, should_carry_youtube_source,
};
use vnotch_core::media::progress::{
    MediaTimelineClassifier, MediaTransportLogic, ProgressEngine, ProgressSnapshot,
    RewindDecisionInput, TICKS_PER_MILLISECOND, TICKS_PER_SECOND, TimelineBoundsSolveInput,
    TimelinePositionSolver,
};
use vnotch_core::media::session::{
    SessionScoreInputs, SessionSwitchInputs, VolumeSessionScoreInput, compute_volume_session_score,
    score_session, should_hold_current_session,
};
use vnotch_core::media::soundcloud::{
    SoundcloudCandidate, extract_track_url, extract_track_urls_from_search_html, is_oembed_match,
    normalize_artwork_url, score_candidate,
};
use vnotch_core::media::spotify::{
    build_canvas_request, generate_totp, parse_canvas_response, parse_musixmatch_track_response,
    parse_spotify_pathfinder_search, score_musixmatch_candidate,
};
use vnotch_core::media::youtube::{
    extract_youtube_video_id_with_mode, parse_iso8601_duration_seconds,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn load_golden(name: &str) -> Result<Value, Box<dyn std::error::Error>> {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../Tests/golden/m10-media-lyrics")
        .join(name);
    let raw = std::fs::read_to_string(&root)
        .map_err(|e| format!("failed to read golden {}: {e}", root.display()))?;
    Ok(serde_json::from_str(&raw)?)
}

fn jstr<'a>(v: &'a Value, k: &str) -> Result<&'a str, String> {
    v[k].as_str().ok_or_else(|| format!("missing string '{k}'"))
}

fn jarr<'a>(v: &'a Value, k: &str) -> Result<&'a Vec<Value>, String> {
    v[k].as_array()
        .ok_or_else(|| format!("missing array '{k}'"))
}

fn jbool(v: &Value, k: &str) -> Result<bool, String> {
    v[k].as_bool().ok_or_else(|| format!("missing bool '{k}'"))
}

fn ji64(v: &Value, k: &str) -> Result<i64, String> {
    v[k].as_i64().ok_or_else(|| format!("missing i64 '{k}'"))
}

fn jf64(v: &Value, k: &str) -> Result<f64, String> {
    v[k].as_f64().ok_or_else(|| format!("missing f64 '{k}'"))
}

#[test]
fn golden_browser_media_policy_cases() -> TestResult {
    let root = load_golden("browser-media-policy-cases.json")?;
    let base_ticks: i64 = 638_700_000_000_000_000;
    for case in jarr(&root, "youtubeAdCases")? {
        verify_youtube_ad_case(case, base_ticks)?;
    }
    verify_junk_and_carry_cases(&root, base_ticks)?;
    for case in jarr(&root, "recoveryPollIntervalsMs")? {
        let elapsed_ticks = ji64(case, "elapsedMs")? * TICKS_PER_MILLISECOND;
        assert_eq!(
            get_awaiting_metadata_poll_interval_ticks(elapsed_ticks),
            ji64(case, "expectedMs")? * TICKS_PER_MILLISECOND
        );
    }
    for case in jarr(&root, "transientSessionGapCases")? {
        let elapsed_ticks = ji64(case, "elapsedMs")? * TICKS_PER_MILLISECOND;
        let (hold, _) = eval_transient_session_gap(&SessionGapEvalInput {
            has_resolved_session: jbool(case, "hasResolvedSession")?,
            has_stable_track: jbool(case, "hasStableTrack")?,
            last_source: jstr(case, "lastSource")?,
            gap_started_utc_ticks: base_ticks,
            now_utc_ticks: base_ticks + elapsed_ticks,
        });
        assert_eq!(hold, jbool(case, "expectedHold")?);
    }
    Ok(())
}

fn verify_junk_and_carry_cases(root: &Value, base_ticks: i64) -> TestResult {
    for case in jarr(root, "junkMetadataCases")? {
        let elapsed = jf64(case, "elapsedSeconds")?;
        #[allow(
            clippy::cast_possible_truncation,
            reason = "Test elapsed seconds are small"
        )]
        let now_ticks = base_ticks + (elapsed * 10_000_000.0) as i64;
        let dec = eval_youtube_junk_metadata(&YouTubeJunkEvalInput {
            is_browser_session: jbool(case, "isBrowserSession")?,
            has_stable_track: jbool(case, "hasStableTrack")?,
            last_source: jstr(case, "lastSource")?,
            has_youtube_window: jbool(case, "hasYouTubeWindow")?,
            transition_started_utc_ticks: base_ticks,
            now_utc_ticks: now_ticks,
        });
        assert_eq!(
            dec.should_hold,
            jbool(case, "expectedHold")?,
            "{}",
            jstr(case, "name")?
        );
    }
    for case in jarr(root, "carrySourceCases")? {
        let carry = should_carry_youtube_source(&CarryYouTubeSourceInput {
            is_browser_session: jbool(case, "isBrowserSession")?,
            hint: jstr(case, "hint")?,
            last_source: jstr(case, "lastSource")?,
            stable_source: jstr(case, "stableSource")?,
            is_completing_ad_transition: jbool(case, "completingAd")?,
        });
        assert_eq!(carry, jbool(case, "expectedCarry")?);
    }
    Ok(())
}

fn offset_ticks(base: i64, secs: f64) -> i64 {
    #[allow(
        clippy::cast_possible_truncation,
        reason = "Test offsets fit cleanly in i64 ticks"
    )]
    {
        base + (secs * 10_000_000.0) as i64
    }
}

fn verify_youtube_ad_case(case: &Value, base_ticks: i64) -> TestResult {
    let started_off = case["transitionStartedOffsetSeconds"]
        .as_f64()
        .filter(|&s| s >= 0.0);
    let started = started_off.map_or(0, |s| offset_ticks(base_ticks, s));
    let now_ticks = offset_ticks(base_ticks, jf64(case, "nowOffsetSeconds")?);
    let dur_ticks = offset_ticks(0, jf64(case, "durationSeconds")?);
    let dec = eval_likely_youtube_ad(&YouTubeAdEvalInputs {
        is_browser_session: jbool(case, "isBrowserSession")?,
        has_stable_track: jbool(case, "hasStableTrack")?,
        last_source: jstr(case, "lastSource")?,
        last_session_key: jstr(case, "lastSessionKey")?,
        current_session_key: jstr(case, "currentSessionKey")?,
        current_track: jstr(case, "currentTrack")?,
        current_duration_ticks: dur_ticks,
        has_youtube_window: jbool(case, "hasYouTubeWindow")?,
        current_track_matches_youtube_window: jbool(case, "currentTrackMatchesYouTubeWindow")?,
        transition_started_utc_ticks: started,
        now_utc_ticks: now_ticks,
    });
    let name = jstr(case, "name")?;
    assert_eq!(dec.should_hold, jbool(case, "expectedHold")?, "{name}");
    assert_eq!(
        dec.was_transition_active,
        jbool(case, "expectedWasActive")?,
        "{name}"
    );
    if jbool(case, "expectedStartedAtNow")? {
        assert_eq!(dec.transition_started_utc_ticks, now_ticks, "{name}");
    }
    Ok(())
}

#[test]
fn golden_lyrics_parsing_cases() -> TestResult {
    let root = load_golden("lyrics-parsing-cases.json")?;
    for case in jarr(&root, "lrcCases")? {
        let parsed = parse_lyrics(jstr(case, "lrc")?.as_bytes(), false, LyricFormatKind::Lrc)?;
        verify_expected_lines(&parsed, jarr(case, "expectedLines")?, jstr(case, "name")?)?;
    }
    for case in jarr(&root, "ttmlCases")? {
        let parsed = parse_lyrics(jstr(case, "xml")?.as_bytes(), false, LyricFormatKind::Ttml)?;
        verify_expected_lines(&parsed, jarr(case, "expectedLines")?, jstr(case, "name")?)?;
    }
    for case in jarr(&root, "timedJsonCases")? {
        verify_timed_json_case(case)?;
    }
    for case in jarr(&root, "normalizationCases")? {
        let raw = jstr(case, "raw")?;
        assert_eq!(
            lyrics_normalize_for_matching(raw),
            jstr(case, "expectedMatchNorm")?
        );
        assert_eq!(
            strip_title_extras(raw, false),
            jstr(case, "expectedTitleStripped")?
        );
    }
    for case in jarr(&root, "providerOrderCases")? {
        let actual: Vec<String> = parse_provider_order(case["raw"].as_str())
            .into_iter()
            .map(|p| LyricsProvider::NAMES[usize::from(p)].to_owned())
            .collect();
        let expected: Vec<String> = jarr(case, "expected")?
            .iter()
            .map(|v| v.as_str().unwrap_or_default().to_owned())
            .collect();
        assert_eq!(actual, expected);
    }
    Ok(())
}

fn verify_timed_json_case(case: &Value) -> TestResult {
    let kind_id = ji64(case, "kind")?;
    let json_str = jstr(case, "json")?;
    let name = jstr(case, "name")?;
    let exp_provider = case["expectedProvider"].as_str().unwrap_or("");
    if kind_id == 2 && !exp_provider.is_empty() {
        let (provider, mux_parsed) =
            parse_lrc_mux_response(json_str.as_bytes()).ok_or("lrc mux returned None")?;
        assert_eq!(provider, exp_provider, "{name}");
        verify_expected_lines(&mux_parsed, jarr(case, "expectedLines")?, name)?;
    }
    let kind = match kind_id {
        2 => LyricFormatKind::TimedJsonStartEnd,
        3 => LyricFormatKind::TimedJsonDuration,
        7 => LyricFormatKind::NetEaseJson,
        other => return Err(format!("unknown golden lyrics kind: {other}").into()),
    };
    let parsed = parse_lyrics(json_str.as_bytes(), false, kind)?;
    verify_expected_lines(&parsed, jarr(case, "expectedLines")?, name)
}

fn verify_expected_lines(
    parsed: &vnotch_core::lyrics::ParsedLyrics,
    expected: &[Value],
    name: &str,
) -> TestResult {
    assert_eq!(
        parsed.lines.len(),
        expected.len(),
        "line count mismatch in {name}"
    );
    for (idx, exp) in expected.iter().enumerate() {
        let line = &parsed.lines[idx];
        assert_eq!(
            parsed.line_text(line),
            jstr(exp, "text")?,
            "{name}[{idx}] text"
        );
        assert_eq!(
            line.start_ticks,
            ji64(exp, "timeMs")? * TICKS_PER_MILLISECOND,
            "{name}[{idx}] ticks"
        );
        if let Some(exp_words) = exp["words"].as_array() {
            verify_expected_words(
                parsed.line_words(line),
                exp_words,
                &format!("{name}[{idx}]"),
            )?;
        }
    }
    Ok(())
}

fn verify_expected_words(
    words: &[vnotch_core::lyrics::ParsedLyricWord],
    exp_words: &[Value],
    prefix: &str,
) -> TestResult {
    assert_eq!(words.len(), exp_words.len(), "{prefix} word count");
    for (w_idx, ew) in exp_words.iter().enumerate() {
        let w = words[w_idx];
        assert_eq!(
            w.start_ticks,
            ji64(ew, "startMs")? * TICKS_PER_MILLISECOND,
            "{prefix}.w[{w_idx}]"
        );
        assert_eq!(
            w.end_ticks,
            ji64(ew, "endMs")? * TICKS_PER_MILLISECOND,
            "{prefix}.w[{w_idx}]"
        );
        assert_eq!(
            i64::from(w.utf8_offset),
            ji64(ew, "offset")?,
            "{prefix}.w[{w_idx}] off"
        );
        assert_eq!(
            i64::from(w.utf8_len),
            ji64(ew, "length")?,
            "{prefix}.w[{w_idx}] len"
        );
    }
    Ok(())
}

#[test]
fn golden_platform_link_metadata_cases() -> TestResult {
    let root = load_golden("platform-link-metadata-cases.json")?;
    for case in jarr(&root, "appIdClassification")? {
        let app_id = jstr(case, "appId")?;
        let expected = MediaPlatform::parse(jstr(case, "expectedPlatform")?);
        assert_eq!(detect_from_app_id(app_id), expected, "appId={app_id}");
        assert_eq!(
            is_browser_app(app_id),
            jbool(case, "expectedIsBrowser")?,
            "browser={app_id}"
        );
    }
    for case in jarr(&root, "windowTitleParsing")? {
        verify_window_title_case(case)?;
    }
    verify_soundcloud_golden(&root["soundcloudMatching"])?;
    verify_youtube_golden(&root)?;
    verify_spotify_golden(&root["spotifyMatching"])
}

fn verify_window_title_case(case: &Value) -> TestResult {
    let extracted = extract_title_from_window(jstr(case, "windowTitle")?, jstr(case, "platform")?);
    assert_eq!(extracted, jstr(case, "expectedExtracted")?);
    if let Some(exp_artist) = case["expectedSpotifyArtist"].as_str() {
        let pair = parse_spotify_window_title(&extracted).ok_or("expected spotify pair")?;
        assert_eq!(pair.0, exp_artist);
        assert_eq!(pair.1, jstr(case, "expectedSpotifyTrack")?);
    }
    if let Some(exp_sc_artist) = case["expectedScArtist"].as_str() {
        let pair = parse_soundcloud_title(&extracted);
        assert_eq!(pair.0, exp_sc_artist);
        assert_eq!(pair.1, jstr(case, "expectedScTrack")?);
    }
    Ok(())
}

fn verify_youtube_golden(root: &Value) -> TestResult {
    for case in jarr(root, "youtubeIsoDurations")? {
        let parsed = parse_iso8601_duration_seconds(jstr(case, "iso")?).unwrap_or(0);
        assert_eq!(parsed, ji64(case, "expectedSeconds")?);
    }
    for case in jarr(root, "youtubeVideoIdExtractions")? {
        let mode = i32::try_from(ji64(case, "mode")?).unwrap_or(2);
        let found = extract_youtube_video_id_with_mode(jstr(case, "input")?, mode);
        assert_eq!(found.is_some(), jbool(case, "expectedFound")?);
        if let Some(exp_id) = case["expectedId"].as_str().filter(|s| !s.is_empty()) {
            assert_eq!(found.as_deref(), Some(exp_id));
        }
    }
    Ok(())
}

fn verify_soundcloud_golden(sc: &Value) -> TestResult {
    for item in jarr(sc, "urlExtractions")? {
        let actual = extract_track_url(jstr(item, "raw")?);
        let exp = item["expected"].as_str().filter(|s| !s.is_empty());
        assert_eq!(actual.as_deref(), exp);
    }
    for item in jarr(sc, "artworkNormalization")? {
        assert_eq!(
            normalize_artwork_url(jstr(item, "raw")?),
            jstr(item, "expected")?
        );
    }
    let urls = extract_track_urls_from_search_html(jstr(sc, "searchHtml")?, 10);
    assert_eq!(
        urls.first().map(String::as_str),
        Some(jstr(sc, "expectedTopUrl")?)
    );
    let cand = SoundcloudCandidate {
        target_title: jstr(sc, "searchTitle")?,
        target_artist: jstr(sc, "searchArtist")?,
        candidate_title: "Midnight City",
        candidate_author: "M83",
    };
    assert!(score_candidate(cand) > 0);
    assert!(is_oembed_match(cand));
    Ok(())
}

fn verify_spotify_golden(sp: &Value) -> TestResult {
    let pf = parse_spotify_pathfinder_search(jstr(sp, "pathfinderJson")?);
    assert_eq!(pf.len(), 1);
    assert_eq!(pf[0].track_id, jstr(sp, "expectedTrackId")?);
    assert_eq!(pf[0].artwork_url, jstr(sp, "expectedCoverUrl")?);
    let formatted = media_metadata_format_spotify_artists(&FormatSpotifyArtistsInput {
        raw_artist: &pf[0].artist,
        primary_artist: "Rick Astley",
        cand_title: &pf[0].title,
        exp_title: "Never Gonna Give You Up",
        cand_dur_ms: 0,
        exp_dur_ms: 0,
    });
    assert_eq!(
        formatted.as_ref().map(|(s, _)| s.as_str()),
        Some(jstr(sp, "expectedArtists")?)
    );

    let hex = jstr(sp, "totpTestSecretHex")?;
    let mut secret = Vec::with_capacity(hex.len() / 2);
    for pair in hex.as_bytes().as_chunks::<2>().0 {
        let s = std::str::from_utf8(pair)?;
        secret.push(u8::from_str_radix(s, 16)?);
    }
    let code = generate_totp(&secret, ji64(sp, "totpTestTimestampMs")?, 30, 6)?;
    assert_eq!(code, jstr(sp, "expectedRfcTotp6")?);
    Ok(())
}

#[test]
fn golden_progress_timeline_solver_cases() -> TestResult {
    let root = load_golden("progress-timeline-solver-cases.json")?;
    for case in jarr(&root, "timelineSolverCases")? {
        verify_timeline_solver_case(case)?;
    }
    let mut classifier = MediaTimelineClassifier::new();
    for step in jarr(&root, "timelineClassifierSequence")? {
        let live = classifier.classify(
            jstr(step, "identity")?,
            (
                jf64(step, "endSeconds")?,
                jf64(step, "seekWindowStartSeconds")?,
                jf64(step, "offsetSeconds")?,
                jbool(step, "isPlaying")?,
            ),
        );
        assert_eq!(live, jbool(step, "expectedLive")?);
    }
    for case in jarr(&root, "rewindCases")? {
        let rewind = MediaTransportLogic::should_rewind_with_bounds(RewindDecisionInput {
            position_seconds: jf64(case, "positionSeconds")?,
            start_seconds: jf64(case, "startSeconds")?,
            end_seconds: jf64(case, "endSeconds")?,
            has_timeline: jbool(case, "hasTimeline")?,
            elapsed_since_rewind_seconds: jf64(case, "elapsedSinceRewindSeconds")?,
            same_session: jbool(case, "sameSession")?,
        });
        assert_eq!(rewind, jbool(case, "expectedRewind")?);
    }
    Ok(())
}

fn verify_timeline_solver_case(case: &Value) -> TestResult {
    let res = TimelinePositionSolver::solve_bounds(TimelineBoundsSolveInput {
        start_seconds: jf64(case, "startSeconds")?,
        end_seconds: jf64(case, "endSeconds")?,
        max_seek_seconds: jf64(case, "maxSeekSeconds")?,
        position_seconds: jf64(case, "positionSeconds")?,
        latency_ms: jf64(case, "latencyMs")?,
        is_initial_or_big_change: jbool(case, "isInitialOrBigChange")?,
        is_new_track: jbool(case, "isNewTrack")?,
        is_browser_timeline_track: jbool(case, "isBrowserTimelineTrack")?,
        is_live_timeline: jbool(case, "isLiveTimeline")?,
        is_playing: jbool(case, "isPlaying")?,
        playback_rate: jf64(case, "playbackRate")?,
    });
    let name = jstr(case, "name")?;
    assert!(
        (res.position_seconds - jf64(case, "expectedPositionSeconds")?).abs() < 0.001,
        "{name}"
    );
    assert!(
        (res.duration_seconds - jf64(case, "expectedDurationSeconds")?).abs() < 0.001,
        "{name}"
    );
    assert_eq!(
        res.is_indeterminate,
        jbool(case, "expectedIndeterminate")?,
        "{name}"
    );
    Ok(())
}

#[test]
fn golden_session_scoring_arbiter_cases() -> TestResult {
    let root = load_golden("session-scoring-arbiter-cases.json")?;
    for case in jarr(&root, "sessionScorerCases")? {
        verify_session_scorer_case(case)?;
    }
    for case in jarr(&root, "switchArbiterCases")? {
        let hold = should_hold_current_session(&SessionSwitchInputs {
            current_is_premium: jbool(case, "currentIsPremium")?,
            best_is_os_current: jbool(case, "bestIsOsCurrent")?,
            best_is_recent_latest_playback: jbool(case, "bestIsRecentLatestPlayback")?,
            current_still_playing: jbool(case, "currentStillPlaying")?,
            best_has_fresh_timeline: jbool(case, "bestHasFreshTimeline")?,
            pending_elapsed_seconds: jf64(case, "pendingElapsedSeconds")?,
        });
        assert_eq!(hold, jbool(case, "expectedHold")?);
    }
    for case in jarr(&root, "volumeScoringCases")? {
        let score = compute_volume_session_score(&VolumeSessionScoreInput {
            process_match: jbool(case, "processMatch")?,
            metadata_match: jbool(case, "metadataMatch")?,
            same_source: jbool(case, "sameSource")?,
            pid: u32::try_from(ji64(case, "pid")?.max(0)).unwrap_or(0),
            last_pid: u32::try_from(ji64(case, "lastPid")?.max(0)).unwrap_or(0),
            same_session: jbool(case, "sameSession")?,
            state: i32::try_from(ji64(case, "state")?).unwrap_or(0),
        });
        assert!((score - jf64(case, "expectedScore")?).abs() < 1e-6);
    }
    Ok(())
}

fn verify_session_scorer_case(case: &Value) -> TestResult {
    let inp = &case["inputs"];
    let actual = score_session(&SessionScoreInputs {
        has_title: jbool(inp, "hasTitle")?,
        has_artist: jbool(inp, "hasArtist")?,
        has_thumbnail: jbool(inp, "hasThumbnail")?,
        artist_is_non_generic: jbool(inp, "artistIsNonGeneric")?,
        is_spotify: jbool(inp, "isSpotify")?,
        is_music: jbool(inp, "isMusic")?,
        is_youtube: jbool(inp, "isYouTube")?,
        is_browser: jbool(inp, "isBrowser")?,
        is_os_current: jbool(inp, "isOsCurrent")?,
        dedicated_music_app_playing: jbool(inp, "dedicatedMusicAppPlaying")?,
        is_active: jbool(inp, "isActive")?,
        play_start_age_seconds: inp["playStartAgeSeconds"].as_f64(),
        latest_playing_age_seconds: inp["latestPlayingAgeSeconds"].as_f64(),
        last_playing_idle_seconds: inp["lastPlayingIdleSeconds"].as_f64(),
        timeline_age_seconds: inp["timelineAgeSeconds"].as_f64(),
        timeline_boost: jbool(inp, "timelineBoost")?,
        timeline_penalty: jbool(inp, "timelinePenalty")?,
    });
    assert_eq!(
        i64::from(actual),
        ji64(case, "expectedScore")?,
        "{}",
        jstr(case, "name")?
    );
    Ok(())
}

#[test]
fn supplemental_krc_canvas_mxm_progress_and_artwork_contracts() -> TestResult {
    verify_krc_and_artwork_contracts()?;
    let req = build_canvas_request("4cOdK2wGLETKBW3PvgPWqT")?;
    assert_ne!(req, Vec::<u8>::new());
    assert_eq!(parse_canvas_response(&[])?, Vec::new());
    let mxm = parse_musixmatch_track_response(
        r#"{"message":{"body":{"track":{"track_id":42,"commontrack_id":99,"track_name":"Hello","artist_name":"Adele","track_length":295,"has_subtitles":1,"has_lyrics":1}}}}"#,
    );
    assert_eq!(mxm.len(), 1);
    assert!(score_musixmatch_candidate(&mxm[0], "Hello", "Adele", 295) >= 100);

    let mut pe = ProgressEngine::new();
    let t0 = 5_000_000_000;
    pe.on_media_snapshot(
        ProgressSnapshot {
            position_ticks: 10 * TICKS_PER_SECOND,
            duration_ticks: 100 * TICKS_PER_SECOND,
            is_playing: true,
            is_youtube: false,
            playback_rate: 1.0,
            is_seek_enabled: true,
            is_indeterminate: false,
            timestamp_utc_ticks: t0,
            sequence_number: 1,
        },
        t0,
    );
    let f = pe.ui_frame(t0 + 2 * TICKS_PER_SECOND);
    assert_eq!(f.position_ticks, 12 * TICKS_PER_SECOND);
    Ok(())
}

fn verify_krc_and_artwork_contracts() -> TestResult {
    let krc_plain = "[0,1200]<0,500,0>Hi <500,500,0>KRC";
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    std::io::Write::write_all(&mut z, krc_plain.as_bytes())?;
    let deflated = z.finish()?;
    let xor_key: [u8; 16] = [
        0x40, 0x47, 0x61, 0x77, 0x5e, 0x32, 0x74, 0x47, 0x51, 0x36, 0x31, 0x2d, 0xce, 0xd2, 0x6e,
        0x69,
    ];
    let mut krc_raw = Vec::from(b"krc1".as_slice());
    for (i, &b) in deflated.iter().enumerate() {
        krc_raw.push(b ^ xor_key[i % xor_key.len()]);
    }
    let decoded = decode_krc_to_utf8(&krc_raw, 1024 * 1024)?;
    assert_eq!(decoded, krc_plain);
    let parsed_krc = parse_lyrics(&krc_raw, false, LyricFormatKind::KugouKrcRaw)?;
    assert_eq!(parsed_krc.lines.len(), 1);
    assert_eq!(parsed_krc.line_words(&parsed_krc.lines[0]).len(), 2);

    let mut px = vec![10u8, 12, 14, 255, 16, 18, 20, 255];
    assert!(apply_brightness_bgra(&mut px)?);
    let bounds = detect_content_bounds(ArtworkBoundsInput::unscaled(&[0u8; 400], 10, 10, 40));
    assert!(!bounds.has_letterbox);
    assert_eq!(compute_square_crop_metrics(160, 90).size, 87);
    assert_eq!(compute_square_crop_metrics(100, 100).size, 100);
    Ok(())
}
