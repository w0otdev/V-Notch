//! Differential tests verifying `vnotch-core::foundation` parity against all 4 M01 golden JSON files.

use std::fs;
use std::path::PathBuf;

use serde::Deserialize;
use vnotch_core::foundation::catalog::{
    CatalogKind, CatalogQuery, catalog_select, youtube_extract_api_key,
};
use vnotch_core::foundation::controls::{
    ProgressInterpolateInput, WordClockInput, calendar_compute_scroll_step,
    highlighted_text_fill_mask_utf16, progress_format_time, progress_interpolate_ticks,
    timer_format_remaining, timer_parse_custom_time, word_clock_format_time,
};
use vnotch_core::foundation::markdown::{
    MarkdownWordSlice, markdown_close_stream_spans_utf8, markdown_plain_preview,
    markdown_reveal_prefix_utf16, markdown_scan_word_spans_utf16,
};
use vnotch_core::foundation::math::{
    VolumeHudStateInput, bezier_samples, damped_spring_build_segments, karaoke_progress,
    update_pulse_rgb, volume_fill_width, volume_hud_state,
};
use vnotch_core::foundation::numberflow::{number_flow_destination, number_flow_split};
use vnotch_core::foundation::orb::{
    ORB_DOT_CAPACITY, OrbDot, OrbFrameKind, OrbSequence, orb_write_frame,
};

fn load_golden(file_name: &str) -> std::io::Result<String> {
    let mut path = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    path.push("..");
    path.push("..");
    path.push("..");
    path.push("Tests");
    path.push("golden");
    path.push("m01-foundation");
    path.push(file_name);
    fs::read_to_string(&path)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AbiAndMathGolden {
    bezier_samples: Vec<BezierCase>,
    karaoke_progress: Vec<KaraokeCase>,
    damped_spring_segments: Vec<DampedSpringCase>,
    volume_fill_width: Vec<VolumeFillCase>,
    update_pulse_rgb: Vec<PulseRgbCase>,
    volume_hud_state: Vec<VolumeHudCase>,
}

#[derive(Deserialize)]
struct BezierCase {
    p1: f64,
    p2: f64,
    intervals: usize,
    expected: Option<Vec<f64>>,
}

#[derive(Deserialize)]
struct KaraokeCase {
    position: f64,
    starts: Vec<f64>,
    ends: Vec<f64>,
    expected: Vec<f64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DampedSpringCase {
    damping_ratio: f64,
    coefficient_count: usize,
}

#[derive(Deserialize)]
struct VolumeFillCase {
    width: f64,
    level: Option<f64>,
    expected: f64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PulseRgbCase {
    elapsed_ms: f64,
    r: u8,
    g: u8,
    b: u8,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VolumeHudCase {
    volume: f64,
    muted: u8,
    tick_count: i32,
    track_width: f64,
    label_width: f64,
    min_left_x: f64,
    expected_pct: i32,
    expected_active_ticks: i32,
    expected_highlight_start: i32,
    expected_icon_codepoint: i32,
    expected_label_offset_x: f64,
}

#[test]
fn golden_abi_and_math_bezier_karaoke_spring() {
    let raw = load_golden("abi-and-math-cases.json").unwrap();
    let doc: AbiAndMathGolden = serde_json::from_str(&raw).unwrap();
    for item in doc.bezier_samples {
        let mut values = vec![0.0; item.intervals + 1];
        bezier_samples(item.p1, item.p2, item.intervals, &mut values).unwrap();
        assert!((values[0] - 0.0).abs() <= 1e-12 && (values[item.intervals] - 1.0).abs() <= 1e-12);
        if let Some(exp) = item.expected {
            values
                .iter()
                .zip(exp)
                .for_each(|(a, e)| assert!((a - e).abs() <= 1e-12));
        }
    }
    for item in doc.karaoke_progress {
        let mut actual = vec![0.0; item.starts.len()];
        karaoke_progress(item.position, &item.starts, &item.ends, &mut actual).unwrap();
        actual
            .iter()
            .zip(item.expected)
            .for_each(|(a, e)| assert!((a - e).abs() <= 1e-12));
    }
    for item in doc.damped_spring_segments {
        let mut coeffs = vec![0.0; item.coefficient_count];
        damped_spring_build_segments(item.damping_ratio, &mut coeffs).unwrap();
        let n = coeffs.len();
        assert!((coeffs[0] - 0.0).abs() <= 1e-12);
        assert!(
            (coeffs[n - 4] + coeffs[n - 3] + coeffs[n - 2] + coeffs[n - 1] - 1.0).abs() <= 1e-12
        );
    }
}

#[test]
fn golden_abi_and_math_volume_hud_and_pulse() {
    let raw = load_golden("abi-and-math-cases.json").unwrap();
    let doc: AbiAndMathGolden = serde_json::from_str(&raw).unwrap();
    for item in doc.volume_fill_width {
        let actual = volume_fill_width(item.width, item.level.unwrap_or(f64::NAN));
        assert!((actual - item.expected).abs() <= 1e-12);
    }
    for item in doc.update_pulse_rgb {
        assert_eq!(update_pulse_rgb(item.elapsed_ms), [item.r, item.g, item.b]);
    }
    for item in doc.volume_hud_state {
        let mut ticks = vec![0u8; usize::try_from(item.tick_count).unwrap()];
        let layout = volume_hud_state(
            &VolumeHudStateInput {
                volume: item.volume,
                muted: item.muted != 0,
                tick_count: item.tick_count,
                track_width: item.track_width,
                label_width: item.label_width,
                min_left_x: item.min_left_x,
            },
            &mut ticks,
        )
        .unwrap();
        assert_eq!(layout.percentage, item.expected_pct);
        assert_eq!(layout.active_ticks, item.expected_active_ticks);
        assert_eq!(layout.highlight_start_tick, item.expected_highlight_start);
        assert_eq!(layout.icon_codepoint, item.expected_icon_codepoint);
        assert!((layout.label_offset_x - item.expected_label_offset_x).abs() <= 1e-6);
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FormattingAndControlsGolden {
    word_clock: Vec<WordClockCase>,
    progress_interpolate: Vec<ProgressInterpolateCase>,
    progress_format_time: Vec<FormatTimeCase>,
    timer_parse: Vec<TimerParseCase>,
    timer_format_remaining: Vec<FormatTimeCase>,
    calendar_scroll: Vec<CalendarScrollCase>,
    highlighted_text: Vec<HighlightedTextCase>,
}

#[derive(Deserialize)]
struct WordClockCase {
    lang: String,
    hour24: i32,
    minute: i32,
    prefix: String,
    oclock: String,
    expected: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProgressInterpolateCase {
    last_pos: i64,
    duration: i64,
    elapsed: i64,
    rate: f64,
    playing: u8,
    throttled: u8,
    web: u8,
    expected_ticks: i64,
    expected_ratio: f64,
}

#[derive(Deserialize)]
struct FormatTimeCase {
    ticks: i64,
    expected: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TimerParseCase {
    input: String,
    expected_valid: bool,
    expected_ticks: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CalendarScrollCase {
    acc: f64,
    delta: i32,
    cur_idx: i32,
    expected_remaining: f64,
    expected_new_idx: i32,
    expected_step_count: i32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HighlightedTextCase {
    text: String,
    query: String,
    expected_matched: bool,
    expected_mask: Vec<u8>,
}

#[test]
fn golden_formatting_word_clock_cases() {
    let raw = load_golden("formatting-and-controls-cases.json").unwrap();
    let doc: FormattingAndControlsGolden = serde_json::from_str(&raw).unwrap();
    for item in doc.word_clock {
        let actual = word_clock_format_time(&WordClockInput {
            lang: &item.lang,
            hour24: item.hour24,
            minute: item.minute,
            prefix: &item.prefix,
            oclock: &item.oclock,
        });
        assert_eq!(actual, item.expected);
    }
}

#[test]
fn golden_formatting_progress_and_timer_cases() {
    let raw = load_golden("formatting-and-controls-cases.json").unwrap();
    let doc: FormattingAndControlsGolden = serde_json::from_str(&raw).unwrap();
    for item in doc.progress_interpolate {
        let (ticks, ratio) = progress_interpolate_ticks(&ProgressInterpolateInput {
            last_position_ticks: item.last_pos,
            duration_ticks: item.duration,
            elapsed_ticks: item.elapsed,
            playback_rate: item.rate,
            is_playing: item.playing != 0,
            is_throttled: item.throttled != 0,
            is_web_or_youtube: item.web != 0,
        });
        assert_eq!(ticks, item.expected_ticks);
        assert!((ratio - item.expected_ratio).abs() <= 1e-9);
    }
    for item in doc.progress_format_time {
        assert_eq!(progress_format_time(item.ticks), item.expected);
    }
    for item in doc.timer_parse {
        let parsed = timer_parse_custom_time(&item.input);
        assert_eq!(parsed.is_some(), item.expected_valid);
        assert_eq!(parsed.unwrap_or(0), item.expected_ticks);
    }
    for item in doc.timer_format_remaining {
        assert_eq!(timer_format_remaining(item.ticks), item.expected);
    }
}

#[test]
fn golden_controls_calendar_and_highlighted_text() {
    let raw = load_golden("formatting-and-controls-cases.json").unwrap();
    let doc: FormattingAndControlsGolden = serde_json::from_str(&raw).unwrap();
    for item in doc.calendar_scroll {
        let res = calendar_compute_scroll_step(item.acc, item.delta, item.cur_idx);
        assert!((res.remaining - item.expected_remaining).abs() <= 1e-6);
        assert_eq!(res.new_idx, item.expected_new_idx);
        assert_eq!(res.step_count, item.expected_step_count);
    }
    for item in doc.highlighted_text {
        let text_u16: Vec<u16> = item.text.encode_utf16().collect();
        let query_u16: Vec<u16> = item.query.encode_utf16().collect();
        let mut mask = vec![0u8; text_u16.len()];
        let matched = highlighted_text_fill_mask_utf16(&text_u16, &query_u16, &mut mask).unwrap();
        assert_eq!(matched, item.expected_matched);
        assert_eq!(mask, item.expected_mask);
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MarkdownAndNumberFlowGolden {
    word_spans: Vec<WordSpansCase>,
    reveal_prefix: Vec<RevealPrefixCase>,
    close_spans: Vec<CloseSpansCase>,
    plain_text_preview: Vec<CloseSpansCase>,
    number_flow_split: Vec<NumberFlowSplitCase>,
    number_flow_destination: Vec<NumberFlowDestCase>,
}

#[derive(Deserialize)]
struct WordSpansCase {
    text: String,
    expected: Vec<WordSpanExpected>,
}

#[derive(Deserialize)]
struct WordSpanExpected {
    start: i32,
    len: i32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RevealPrefixCase {
    text: String,
    words: usize,
    expected_end: usize,
}

#[derive(Deserialize)]
struct CloseSpansCase {
    markdown: String,
    expected: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NumberFlowSplitCase {
    text: String,
    previous: String,
    expected_parts: Vec<NumberFlowPartExpected>,
}

#[derive(Deserialize)]
struct NumberFlowPartExpected {
    key: String,
    #[serde(rename = "char")]
    ch: String,
    digit: i8,
    trend: i8,
    radix: u8,
}

#[derive(Deserialize)]
struct NumberFlowDestCase {
    current: f64,
    digit: i32,
    trend: i32,
    radix: i32,
    expected: f64,
}

#[test]
fn golden_markdown_cases_match_100_percent() {
    let raw = load_golden("markdown-and-numberflow-cases.json").unwrap();
    let doc: MarkdownAndNumberFlowGolden = serde_json::from_str(&raw).unwrap();
    for item in doc.word_spans {
        let u16_text: Vec<u16> = item.text.encode_utf16().collect();
        let mut buf = vec![MarkdownWordSlice::default(); item.expected.len() + 2];
        let written = markdown_scan_word_spans_utf16(&u16_text, Some(&mut buf));
        assert_eq!(written, item.expected.len());
        for (a, e) in buf[..written].iter().zip(item.expected) {
            assert_eq!((a.start, a.len), (e.start, e.len));
        }
    }
    for item in doc.reveal_prefix {
        let u16_text: Vec<u16> = item.text.encode_utf16().collect();
        assert_eq!(
            markdown_reveal_prefix_utf16(&u16_text, item.words).unwrap(),
            item.expected_end
        );
    }
    for item in doc.close_spans {
        assert_eq!(
            markdown_close_stream_spans_utf8(&item.markdown),
            item.expected
        );
    }
    for item in doc.plain_text_preview {
        assert_eq!(markdown_plain_preview(&item.markdown), item.expected);
    }
}

#[test]
fn golden_numberflow_cases_match_100_percent() {
    let raw = load_golden("markdown-and-numberflow-cases.json").unwrap();
    let doc: MarkdownAndNumberFlowGolden = serde_json::from_str(&raw).unwrap();
    let mut parts = Vec::new();
    for item in doc.number_flow_split {
        number_flow_split(&item.text, &item.previous, '.', &mut parts);
        assert_eq!(parts.len(), item.expected_parts.len());
        for (a, e) in parts.iter().zip(item.expected_parts) {
            assert_eq!(a.legacy_key(), e.key);
            assert_eq!(a.codepoint, e.ch.chars().next().unwrap());
            assert_eq!((a.digit, a.trend, a.radix), (e.digit, e.trend, e.radix));
        }
    }
    for item in doc.number_flow_destination {
        let actual = number_flow_destination(item.current, item.digit, item.trend, item.radix);
        assert!((actual - item.expected).abs() <= 1e-12);
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OrbAndCatalogGolden {
    thinking_orb: Vec<ThinkingOrbCase>,
    #[serde(rename = "agentOrbSequenceSeed420First12")]
    agent_orb_sequence_seed_420_first_12: Vec<String>,
    catalog_select: Vec<CatalogSelectCase>,
    youtube_api_key: Vec<YouTubeApiKeyCase>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ThinkingOrbCase {
    state: String,
    size: f64,
    seconds: f64,
    expected_count: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CatalogSelectCase {
    name: String,
    kind: i32,
    title: String,
    artist: String,
    album: String,
    milliseconds: i64,
    json: String,
    expected_text: Option<String>,
    expected_key: Option<String>,
    expected_id: Option<i64>,
    expected_api_code: Option<i32>,
}

#[derive(Deserialize)]
struct YouTubeApiKeyCase {
    html: String,
    expected: Option<String>,
}

#[test]
fn golden_orb_frames_match_100_percent() {
    let raw = load_golden("orb-and-catalog-cases.json").unwrap();
    let doc: OrbAndCatalogGolden = serde_json::from_str(&raw).unwrap();
    let mut dots = [OrbDot::default(); ORB_DOT_CAPACITY];
    for item in doc.thinking_orb {
        let kind = match item.state.as_str() {
            "Working" => OrbFrameKind::Working,
            "Composing" => OrbFrameKind::Composing,
            "Solving" => OrbFrameKind::ThinkingSolving,
            "Searching" => OrbFrameKind::Searching,
            "Shaping" => OrbFrameKind::Shaping,
            _ => {
                assert_eq!(item.state, "Listening");
                OrbFrameKind::Listening
            }
        };
        let count = orb_write_frame(kind, item.size, item.seconds, &mut dots).unwrap();
        assert_eq!(count, item.expected_count);
        for i in 0..count {
            assert!(
                dots[i].x.is_finite()
                    && dots[i].y.is_finite()
                    && dots[i].z.is_finite()
                    && dots[i].radius >= 0.3
            );
            assert!(i == 0 || dots[i].z >= dots[i - 1].z);
        }
    }
}

#[test]
fn golden_orb_sequence_matches_100_percent() {
    let raw = load_golden("orb-and-catalog-cases.json").unwrap();
    let doc: OrbAndCatalogGolden = serde_json::from_str(&raw).unwrap();
    let mut seq = OrbSequence::with_dotnet_seed(420);
    let actual_names: Vec<&str> = (0..doc.agent_orb_sequence_seed_420_first_12.len())
        .map(|_| match seq.next_state() {
            vnotch_core::foundation::orb::AgentOrbState::Searching => "Searching",
            vnotch_core::foundation::orb::AgentOrbState::Shaping => "Shaping",
            vnotch_core::foundation::orb::AgentOrbState::Listening => "Listening",
            vnotch_core::foundation::orb::AgentOrbState::Solving => "Solving",
        })
        .collect();
    assert_eq!(actual_names, doc.agent_orb_sequence_seed_420_first_12);
}

#[test]
fn golden_catalog_cases_match_100_percent() {
    let raw = load_golden("orb-and-catalog-cases.json").unwrap();
    let doc: OrbAndCatalogGolden = serde_json::from_str(&raw).unwrap();
    for item in doc.catalog_select {
        let kind = CatalogKind::try_from(item.kind).unwrap();
        let res = catalog_select(
            item.json.as_bytes(),
            kind,
            &CatalogQuery {
                title: &item.title,
                artist: &item.artist,
                album: &item.album,
                target_ms: item.milliseconds,
                context_bytes: &[],
                context_id: 0,
            },
        );
        if item.name == "malformed_json_returns_empty" {
            assert!(res.is_err());
            continue;
        }
        let sel = res.unwrap();
        if let Some(exp_text) = item.expected_text {
            assert_eq!(sel.text, exp_text, "case {}", item.name);
        }
        if let Some(exp_key) = item.expected_key {
            assert_eq!(sel.key, exp_key, "case {}", item.name);
        }
        if let Some(exp_id) = item.expected_id {
            assert_eq!(sel.id, exp_id, "case {}", item.name);
        }
        if let Some(exp_code) = item.expected_api_code {
            assert_eq!(sel.api_code, exp_code, "case {}", item.name);
        }
    }
}

#[test]
fn golden_youtube_api_key_matches_100_percent() {
    let raw = load_golden("orb-and-catalog-cases.json").unwrap();
    let doc: OrbAndCatalogGolden = serde_json::from_str(&raw).unwrap();
    for item in doc.youtube_api_key {
        assert_eq!(
            youtube_extract_api_key(item.html.as_bytes()).unwrap(),
            item.expected
        );
    }
}
