//! Criterion microbenchmarks for M10 Media & Lyrics (`vnotch-core` and `vnotch_rust`).
#![forbid(unsafe_code)]
#![allow(
    missing_docs,
    reason = "criterion_group! macro generates an undocumented pub fn benches()"
)]

use std::fmt::Write as _;
use std::hint::black_box;

use criterion::measurement::WallTime;
use criterion::{BenchmarkGroup, Criterion, criterion_group, criterion_main};
use vnotch_core::lyrics::{
    LYRIC_TIMELINE_FLAG_PLAYING, LyricFormatKind, NetEaseScoreInput, clean_artist_span,
    decode_krc_to_utf8, eval_lyric_timeline, lyrics_normalize_for_matching,
    normalize_provider_order, parse_lyrics, score_netease_candidate, strip_title_extras,
};
use vnotch_core::media::artwork::{ArtworkBoundsInput, detect_content_bounds};
use vnotch_core::media::progress::{
    ProgressEngine, ProgressSnapshot, ProgressState, RENDER_FLAG_IS_BROWSER_SOURCE,
    RENDER_FLAG_IS_VISIBLE, RenderProgressEvalInput, TimelinePositionSolver, TimelineSolveInput,
    eval_render_progress_step,
};
use vnotch_core::media::session::{
    SessionScoreInputs, SessionSwitchInputs, score_session, should_hold_current_session,
};
use vnotch_core::media::spotify::{
    DEFAULT_TOTP_DIGITS, DEFAULT_TOTP_PERIOD_SECS, build_canvas_request, decode_totp_cipher_secret,
    generate_totp, parse_canvas_response,
};
use vnotch_core::media::youtube::{YoutubeParseKind, parse_youtube_payload};
use vnotch_rust::{VnArtworkBoundsRequest, VnArtworkBoundsResult, vn_media_artwork_detect_bounds};

fn build_amll_ttml_50kb() -> String {
    let mut xml = String::with_capacity(56_000);
    xml.push_str(
        r#"<tt xmlns="http://www.w3.org/ns/ttml" xmlns:ttm="http://www.w3.org/ns/ttml#metadata"><body><div>"#,
    );
    for idx in 0..380 {
        let start_ms = idx * 450;
        let _ = write!(
            xml,
            r#"<p begin="00:{m:02}.{s:03}" end="00:{m2:02}.{s2:03}"><span begin="00:{m:02}.{s:03}" end="00:{m2:02}.{s2:03}">Line {idx} word one two three four</span></p>"#,
            m = (start_ms / 60_000) % 60,
            s = start_ms % 60_000 / 1000,
            m2 = ((start_ms + 400) / 60_000) % 60,
            s2 = (start_ms + 400) % 60_000 / 1000,
        );
    }
    xml.push_str("</div></body></tt>");
    xml
}

fn build_krc_stored_zlib_xor(plain: &[u8]) -> Vec<u8> {
    const KEY: [u8; 16] = [
        64, 71, 97, 119, 94, 50, 116, 71, 81, 54, 49, 45, 206, 210, 110, 105,
    ];
    let len = u16::try_from(plain.len()).unwrap_or(u16::MAX);
    let body = &plain[..usize::from(len)];
    let (mut s1, mut s2) = (1u32, 0u32);
    for &b in body {
        s1 = (s1 + u32::from(b)) % 65_521;
        s2 = (s2 + s1) % 65_521;
    }
    let adler = (s2 << 16) | s1;
    let mut zlib = Vec::with_capacity(body.len() + 11);
    zlib.extend_from_slice(&[0x78, 0x01, 0x01]);
    zlib.extend_from_slice(&len.to_le_bytes());
    zlib.extend_from_slice(&(!len).to_le_bytes());
    zlib.extend_from_slice(body);
    zlib.extend_from_slice(&adler.to_be_bytes());

    let mut krc = Vec::with_capacity(4 + zlib.len());
    krc.extend_from_slice(b"krc1");
    for (idx, &b) in zlib.iter().enumerate() {
        krc.push(b ^ KEY[idx & 15]);
    }
    krc
}

fn build_netease_yrc_payload() -> String {
    let mut out = String::with_capacity(8_192);
    for idx in 0..120 {
        let base_ms = idx * 1_800;
        let _ = writeln!(
            out,
            "[{base_ms},1600]({base_ms},400,0)First ({w2},400,0)word ({w3},400,0)line ({w4},400,0){idx}",
            w2 = base_ms + 400,
            w3 = base_ms + 800,
            w4 = base_ms + 1_200,
        );
    }
    out
}

fn build_youtube_64kb_payloads() -> (String, String) {
    let mut timed = String::with_capacity(65_536);
    timed.push('[');
    for idx in 0..950 {
        if idx > 0 {
            timed.push(',');
        }
        let _ = write!(
            timed,
            r#"{{"time":{},"duration":1200,"text":"Caption segment {idx} with rhythmic lyrics"}}"#,
            idx * 1_250
        );
    }
    timed.push(']');

    let mut innertube = String::with_capacity(65_536);
    innertube.push_str(
        r#"{"videoDetails":{"videoId":"dQw4w9WgXcQ","title":"Sample Video","author":"Channel","lengthSeconds":"213","isLiveContent":false},"captions":{"playerCaptionsTracklistRenderer":{"captionTracks":["#,
    );
    for idx in 0..380 {
        if idx > 0 {
            innertube.push(',');
        }
        let _ = write!(
            innertube,
            r#"{{"baseUrl":"https://www.youtube.com/api/timedtext?v=dQw4w9WgXcQ&lang=en&idx={idx}","name":{{"simpleText":"English {idx}"}},"vssId":".en","languageCode":"en","kind":"","isTranslatable":true}}"#
        );
    }
    innertube.push_str("]}}}");
    (timed, innertube)
}

fn build_canvas_response_fixture() -> Vec<u8> {
    fn push_str_field(dst: &mut Vec<u8>, field_num: u8, s: &str) {
        dst.push((field_num << 3) | 2);
        let len = u8::try_from(s.len()).unwrap_or(0);
        dst.push(len);
        dst.extend_from_slice(&s.as_bytes()[..usize::from(len)]);
    }
    let mut msg = Vec::new();
    push_str_field(&mut msg, 1, "canvas-id-01");
    push_str_field(
        &mut msg,
        2,
        "https://canvaz.scdn.co/upload/artist/video.mp4",
    );
    push_str_field(&mut msg, 5, "spotify:track:4uLU6hMCjMI75M1A2tKUQC");
    push_str_field(&mut msg, 6, "spotify:canvas:0123456789abcdef");

    let mut outer = Vec::new();
    outer.push((1 << 3) | 2);
    outer.push(u8::try_from(msg.len()).unwrap_or(0));
    outer.extend_from_slice(&msg);
    outer
}

fn build_10_session_inputs() -> [SessionScoreInputs; 10] {
    core::array::from_fn(|i| {
        let age = f64::from(u32::try_from(i).unwrap_or(0));
        SessionScoreInputs {
            has_title: true,
            has_artist: i % 2 == 0,
            has_thumbnail: i % 3 == 0,
            artist_is_non_generic: i < 7,
            is_spotify: i == 0,
            is_music: i == 1,
            is_youtube: i == 2 || i == 3,
            is_browser: i >= 4,
            is_os_current: i == 0,
            dedicated_music_app_playing: true,
            is_active: i < 4,
            play_start_age_seconds: Some(age * 3.5),
            latest_playing_age_seconds: Some(age * 1.2),
            last_playing_idle_seconds: None,
            timeline_age_seconds: Some(0.5),
            timeline_boost: i == 0,
            timeline_penalty: i > 6,
        }
    })
}

fn bench_session_score_and_arbiter_10_sessions(group: &mut BenchmarkGroup<'_, WallTime>) {
    let sessions = build_10_session_inputs();
    let switch_inputs = SessionSwitchInputs {
        current_is_premium: true,
        best_is_recent_latest_playback: false,
        best_is_os_current: false,
        current_still_playing: true,
        best_has_fresh_timeline: false,
        pending_elapsed_seconds: 1.25,
    };
    group.bench_function("bench_session_score_and_arbiter_10_sessions", |b| {
        b.iter(|| {
            let mut best = i32::MIN;
            for item in &sessions {
                best = best.max(score_session(black_box(item)));
            }
            let hold = should_hold_current_session(black_box(&switch_inputs));
            black_box((best, hold))
        });
    });
}

fn bench_progress_tick_and_timeline_solver(group: &mut BenchmarkGroup<'_, WallTime>) {
    let mut engine = ProgressEngine::new();
    engine.on_media_snapshot(
        ProgressSnapshot {
            position_ticks: 450_000_000,
            duration_ticks: 2_100_000_000,
            is_playing: true,
            is_youtube: false,
            playback_rate: 1.0,
            is_seek_enabled: true,
            is_indeterminate: false,
            timestamp_utc_ticks: 1_000_000_000,
            sequence_number: 1,
        },
        1_000_000_000,
    );
    let solve_in = TimelineSolveInput {
        reported_position_ms: 45_000,
        reported_duration_ms: 210_000,
        snapshot_age_ms: 240,
        playback_rate: 1.0,
        is_playing: true,
        is_live: false,
        is_browser: false,
        previous_position_ms: 44_900,
    };
    let mut tick_now = 1_000_166_667i64;
    group.bench_function("bench_progress_tick_and_timeline_solver", |b| {
        b.iter(|| {
            tick_now += 166_667;
            let frame = engine.ui_frame(black_box(tick_now));
            let solved = TimelinePositionSolver::solve(black_box(solve_in));
            black_box((frame, solved))
        });
    });
}

fn bench_lyrics_parse_amll_ttml_50kb(group: &mut BenchmarkGroup<'_, WallTime>) {
    let ttml = build_amll_ttml_50kb();
    group.bench_function("bench_lyrics_parse_amll_ttml_50kb", |b| {
        b.iter(|| {
            black_box(parse_lyrics(
                black_box(ttml.as_bytes()),
                false,
                LyricFormatKind::Ttml,
            ))
        });
    });
}

fn bench_lyrics_parse_krc_zlib_xor(group: &mut BenchmarkGroup<'_, WallTime>) {
    let mut plain = String::with_capacity(8_192);
    for idx in 0..80 {
        let ms = idx * 1_500;
        let _ = writeln!(
            plain,
            "[{ms},1200]<0,400,0>Kugou <400,400,0>word <800,400,0>{idx}"
        );
    }
    let krc = build_krc_stored_zlib_xor(plain.as_bytes());
    group.bench_function("bench_lyrics_parse_krc_zlib_xor", |b| {
        b.iter(|| {
            let txt = decode_krc_to_utf8(black_box(&krc), 1024 * 1024);
            let parsed = parse_lyrics(black_box(&krc), false, LyricFormatKind::KugouKrcRaw);
            black_box((txt, parsed))
        });
    });
}

fn bench_lyrics_parse_netease_yrc(group: &mut BenchmarkGroup<'_, WallTime>) {
    let yrc = build_netease_yrc_payload();
    group.bench_function("bench_lyrics_parse_netease_yrc", |b| {
        b.iter(|| {
            black_box(parse_lyrics(
                black_box(yrc.as_bytes()),
                false,
                LyricFormatKind::NetEaseYrc,
            ))
        });
    });
}

fn bench_lyrics_normalize_matching(group: &mut BenchmarkGroup<'_, WallTime>) {
    let score_in = NetEaseScoreInput {
        target_title: "Midnight City (Official Music Video) [feat. M83]",
        target_artist: "M83 - Topic",
        target_duration_sec: 244,
        cand_title: "Midnight City",
        cand_artists: "M83|Anthony Gonzalez",
        cand_duration_ms: 244_120,
    };
    group.bench_function("bench_lyrics_normalize_matching", |b| {
        b.iter(|| {
            let norm = lyrics_normalize_for_matching(black_box(score_in.target_title));
            let stripped = strip_title_extras(black_box(score_in.target_title), false);
            let artist = clean_artist_span(black_box(score_in.target_artist));
            let score = score_netease_candidate(black_box(&score_in));
            black_box((norm, stripped, artist, score))
        });
    });
}

fn bench_youtube_json3_64kb(group: &mut BenchmarkGroup<'_, WallTime>) {
    let (timed_json, innertube_json) = build_youtube_64kb_payloads();
    group.bench_function("bench_youtube_json3_64kb", |b| {
        b.iter(|| {
            let parsed = parse_lyrics(
                black_box(timed_json.as_bytes()),
                false,
                LyricFormatKind::TimedJsonDuration,
            );
            let yt = parse_youtube_payload(
                YoutubeParseKind::InnerTubePlayer,
                black_box(&innertube_json),
            );
            black_box((parsed, yt))
        });
    });
}

fn bench_spotify_totp_and_canvas_protobuf(group: &mut BenchmarkGroup<'_, WallTime>) {
    let cipher = [150u8, 11, 148, 247, 100, 230, 128, 70, 200];
    let canvas_resp = build_canvas_response_fixture();
    group.bench_function("bench_spotify_totp_and_canvas_protobuf", |b| {
        b.iter(|| {
            let secret = decode_totp_cipher_secret(black_box(&cipher));
            let totp = generate_totp(
                black_box(&secret),
                1_740_000_000_000,
                DEFAULT_TOTP_PERIOD_SECS,
                DEFAULT_TOTP_DIGITS,
            );
            let req = build_canvas_request(black_box("4uLU6hMCjMI75M1A2tKUQC"));
            let parsed = parse_canvas_response(black_box(&canvas_resp));
            black_box((totp, req, parsed))
        });
    });
}

fn make_1080p_letterbox_bgra() -> Vec<u8> {
    const W: usize = 1920;
    const H: usize = 1080;
    let stride = W * 4;
    let mut pixels = vec![0u8; W * H * 4];
    for y in 120..(H - 120) {
        let row = y * stride;
        for x in 240..(W - 240) {
            let off = row + x * 4;
            pixels[off..off + 4].copy_from_slice(&[180, 210, 240, 255]);
        }
    }
    pixels
}

fn bench_artwork_bounds_1080p(group: &mut BenchmarkGroup<'_, WallTime>) {
    const W: i32 = 1920;
    const H: i32 = 1080;
    let stride = W * 4;
    let pixels = make_1080p_letterbox_bgra();
    let core_in = ArtworkBoundsInput::unscaled(&pixels, W, H, stride);
    let ffi_req = VnArtworkBoundsRequest {
        bgra_pixels: pixels.as_ptr(),
        scale_x: 1.0,
        scale_y: 1.0,
        pixels_len: i32::try_from(pixels.len()).unwrap_or(0),
        stride,
        sw: W,
        sh: H,
        width: W,
        height: H,
    };
    let mut ffi_out = VnArtworkBoundsResult::default();
    group.bench_function("bench_artwork_bounds_1080p", |b| {
        b.iter(|| {
            let core_res = detect_content_bounds(black_box(core_in));
            let status = vn_media_artwork_detect_bounds(&raw const ffi_req, &raw mut ffi_out);
            black_box((core_res, status, ffi_out))
        });
    });
}

fn bench_pll_render_and_lyric_timeline(group: &mut BenchmarkGroup<'_, WallTime>) {
    let lines: Vec<i64> = (0..250).map(|i| i * 18_000_000).collect();
    let render_in = RenderProgressEvalInput {
        display_ratio: 0.412,
        raw_target_ratio: 0.415,
        duration_ticks: 2_400_000_000,
        render_now_ticks: 639_000_000_500_000_000,
        suppress_seek_until_ticks: 0,
        allow_backward_until_ticks: 0,
        block_backward_until_ticks: 0,
        pending_anomaly_since_ticks: 0,
        state: ProgressState::Playing,
        flags: RENDER_FLAG_IS_VISIBLE | RENDER_FLAG_IS_BROWSER_SOURCE,
    };
    group.bench_function("bench_pll_render_eval_and_lyric_timeline_250", |b| {
        b.iter(|| {
            let r = eval_render_progress_step(black_box(&render_in));
            let l = eval_lyric_timeline(
                black_box(&lines),
                black_box(1_950_000_000),
                LYRIC_TIMELINE_FLAG_PLAYING,
            );
            let p = normalize_provider_order(black_box(Some("lrc mux, QQ Music")));
            black_box((r, l, p))
        });
    });
}

fn m10_benches(c: &mut Criterion) {
    let mut group = c.benchmark_group("m10_media_lyrics");
    bench_session_score_and_arbiter_10_sessions(&mut group);
    bench_progress_tick_and_timeline_solver(&mut group);
    bench_pll_render_and_lyric_timeline(&mut group);
    bench_lyrics_parse_amll_ttml_50kb(&mut group);
    bench_lyrics_parse_krc_zlib_xor(&mut group);
    bench_lyrics_parse_netease_yrc(&mut group);
    bench_lyrics_normalize_matching(&mut group);
    bench_youtube_json3_64kb(&mut group);
    bench_spotify_totp_and_canvas_protobuf(&mut group);
    bench_artwork_bounds_1080p(&mut group);
    group.finish();
}

criterion_group!(benches, m10_benches);
criterion_main!(benches);
