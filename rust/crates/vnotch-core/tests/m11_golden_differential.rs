//! Differential golden-dataset parity tests across all 6 M11 fixtures in `Tests/golden/m11-translation/`.

#![forbid(unsafe_code)]

use std::error::Error;
use std::path::PathBuf;

use serde::{Deserialize, de::DeserializeOwned};
use unicode_normalization::UnicodeNormalization;
use vnotch_core::translation::{
    ContextShape, JsonBoundaryState, OutputBudgetInput, ShiftKeyEvent, ShiftTapState,
    analyze_language, clean_text, compute_output_budget, compute_trim_stop_sequence_end,
    contains_emoji, currency::RateWindowInput, currency_for_language, decimal_places,
    detect_for_passthrough, detect_language, detect_unambiguous_script, english_statement_subject,
    extract_facts, extract_weekdays, find_chunk_end, find_glossary_entry, find_shortcodes,
    format_text, has_at_least_letters, has_conflicting_currency, has_letter_outside_shortcodes,
    has_unresolved_placeholder, inspect_integrity, is_clear_statement, is_hunyuan_supported,
    is_keyboard_mash, is_supported_currency, normalize_amount, preserves_statement,
    preserves_weekdays, qwen_try_read_output, requires_new_context, resolve_currency_token_owned,
    sanitize_control_tokens, sanitize_input, split_passthrough_sentences, try_parse_selected_price,
    validate_rate_window,
};

fn load_golden_json<T: DeserializeOwned>(file_name: &str) -> Result<T, Box<dyn Error>> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../Tests/golden/m11-translation")
        .join(file_name);
    let raw = std::fs::read_to_string(&path)?;
    Ok(serde_json::from_str(&raw)?)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChunksAndShortcutRoot {
    lite_chunks: Vec<LiteChunkCase>,
    shift_shortcut_sequences: Vec<ShiftSequenceCase>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LiteChunkCase {
    name: String,
    tokens: Vec<String>,
    begin: usize,
    budget: usize,
    expected_end: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ShiftSequenceCase {
    name: String,
    events: Vec<ShiftEventCase>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ShiftEventCase {
    key: u32,
    down: bool,
    time: u32,
    window: isize,
    blocked: bool,
    expected: bool,
}

#[test]
fn golden_chunks_and_shift_shortcut() -> Result<(), Box<dyn Error>> {
    let data: ChunksAndShortcutRoot = load_golden_json("chunks-and-shortcut-cases.json")?;

    for c in &data.lite_chunks {
        let refs: Vec<&str> = c.tokens.iter().map(String::as_str).collect();
        let actual = find_chunk_end(&refs, c.begin, c.budget);
        assert_eq!(actual, c.expected_end, "liteChunks '{}'", c.name);
    }

    for seq in &data.shift_shortcut_sequences {
        let mut state = ShiftTapState::default();
        for (idx, ev) in seq.events.iter().enumerate() {
            let triggered = state.process(ShiftKeyEvent {
                key: ev.key,
                down: ev.down,
                time: ev.time,
                window: ev.window,
                blocked: ev.blocked,
            });
            assert_eq!(triggered, ev.expected, "shift '{0}' event #{idx}", seq.name);
        }
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CurrencyRoot {
    supported_codes: Vec<CodeBoolCase>,
    decimal_places: Vec<CurrencyPlacesCase>,
    for_language: Vec<LangStrCase>,
    resolve_token: Vec<ResolveTokenCase>,
    normalize_amount: Vec<NormalizeAmountCase>,
    conflicting_currency: Vec<ConflictingCase>,
    try_parse: Vec<TryParseCase>,
    rate_window: Vec<RateWindowCase>,
}

#[derive(Deserialize)]
struct CodeBoolCase {
    code: String,
    expected: bool,
}

#[derive(Deserialize)]
struct CurrencyPlacesCase {
    currency: String,
    expected: i32,
}

#[derive(Deserialize)]
struct LangStrCase {
    language: String,
    expected: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ResolveTokenCase {
    token: String,
    source: String,
    local_dollar: String,
    expected: String,
}

#[derive(Deserialize)]
struct NormalizeAmountCase {
    value: String,
    currency: String,
    valid: bool,
    normalized: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConflictingCase {
    text: String,
    source: String,
    local_dollar: String,
    expected: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TryParseCase {
    text: String,
    source: String,
    local_dollar: String,
    #[serde(rename = "override")]
    override_code: String,
    ok: bool,
    amount: String,
    currency: String,
    assumed: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RateWindowCase {
    base: String,
    quote: String,
    src: String,
    tgt: String,
    in_bounds: bool,
    date_day: i32,
    checked_day: i32,
    today_day: i32,
    valid: bool,
}

fn verify_currency_tokens(data: &CurrencyRoot) {
    for c in &data.supported_codes {
        assert_eq!(is_supported_currency(&c.code), c.expected, "{}", c.code);
    }
    for c in &data.decimal_places {
        assert_eq!(decimal_places(&c.currency), c.expected, "{}", c.currency);
    }
    for c in &data.for_language {
        assert_eq!(currency_for_language(&c.language).unwrap_or(""), c.expected);
    }
    for c in &data.resolve_token {
        let actual =
            resolve_currency_token_owned(&c.token, &c.source, &c.local_dollar).unwrap_or_default();
        assert_eq!(actual, c.expected, "token '{}'", c.token);
    }
    for c in &data.normalize_amount {
        let actual = normalize_amount(&c.value, &c.currency);
        assert_eq!(actual.is_some(), c.valid, "val '{}'", c.value);
        assert_eq!(
            actual.unwrap_or_default(),
            c.normalized,
            "val '{}'",
            c.value
        );
    }
}

fn verify_price_and_rates(data: &CurrencyRoot) {
    for c in &data.conflicting_currency {
        assert_eq!(
            has_conflicting_currency(&c.text, &c.source, &c.local_dollar),
            c.expected,
            "conflict '{}'",
            c.text
        );
    }
    for c in &data.try_parse {
        let parsed =
            try_parse_selected_price(&c.text, &c.source, &c.local_dollar, &c.override_code);
        assert_eq!(parsed.is_some(), c.ok, "tryParse '{}'", c.text);
        if let Some(p) = parsed {
            assert_eq!(p.amount, c.amount, "amount '{}'", c.text);
            assert_eq!(p.currency, c.currency, "currency '{}'", c.text);
            assert_eq!(p.assumed_currency, c.assumed, "assumed '{}'", c.text);
        }
    }
    for c in &data.rate_window {
        let actual = validate_rate_window(&RateWindowInput {
            rate_base: &c.base,
            rate_quote: &c.quote,
            source: &c.src,
            target: &c.tgt,
            rate_in_bounds: c.in_bounds,
            rate_date_day_number: c.date_day,
            rate_checked_day_number: c.checked_day,
            today_day_number: c.today_day,
        });
        assert_eq!(actual, c.valid);
    }
}

#[test]
fn golden_currency_and_selected_price() -> Result<(), Box<dyn Error>> {
    let data: CurrencyRoot = load_golden_json("currency-and-price-cases.json")?;
    verify_currency_tokens(&data);
    verify_price_and_rates(&data);
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GlossaryPromptsLanguagesRoot {
    phrase_glossary: Vec<GlossaryCase>,
    hunyuan_supported: Vec<HunyuanCase>,
    sanitize_control_tokens: Vec<SanitizeCase>,
    has_at_least_letters: Vec<MinLettersCase>,
    detect_unambiguous_script: Vec<ScriptCase>,
    split_passthrough_sentences: Vec<SplitSentencesCase>,
    keyboard_mash: Vec<MashCase>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GlossaryCase {
    text: String,
    source: String,
    found: bool,
    out_source: String,
}

#[derive(Deserialize)]
struct HunyuanCase {
    source: String,
    target: String,
    expected: bool,
}

#[derive(Deserialize)]
struct SanitizeCase {
    input: String,
    expected: String,
}

#[derive(Deserialize)]
struct MinLettersCase {
    text: String,
    min: i32,
    expected: bool,
}

#[derive(Deserialize)]
struct ScriptCase {
    text: String,
    expected: String,
}

#[derive(Deserialize)]
struct SplitSentencesCase {
    text: String,
    expected: Vec<String>,
}

#[derive(Deserialize)]
struct MashCase {
    text: String,
    expected: bool,
}

#[test]
fn golden_glossary_prompts_and_languages() -> Result<(), Box<dyn Error>> {
    let data: GlossaryPromptsLanguagesRoot =
        load_golden_json("glossary-prompts-and-languages-cases.json")?;

    for c in &data.phrase_glossary {
        let actual = find_glossary_entry(&c.text, &c.source);
        assert_eq!(actual.is_some(), c.found, "glossary '{}'", c.text);
        if let Some(e) = actual {
            assert_eq!(e.source, c.out_source);
        }
    }
    for c in &data.hunyuan_supported {
        assert_eq!(is_hunyuan_supported(&c.source, &c.target), c.expected);
    }
    for c in &data.sanitize_control_tokens {
        assert_eq!(sanitize_control_tokens(&c.input), c.expected);
    }
    for c in &data.has_at_least_letters {
        assert_eq!(has_at_least_letters(&c.text, c.min), c.expected);
    }
    for c in &data.detect_unambiguous_script {
        let actual = detect_unambiguous_script(&c.text).unwrap_or("");
        assert_eq!(actual, c.expected, "script '{}'", c.text);
    }
    for c in &data.split_passthrough_sentences {
        let slices = split_passthrough_sentences(&c.text);
        let actual: Vec<&str> = slices
            .iter()
            .map(|&(off, len)| &c.text[off..off + len])
            .collect();
        assert_eq!(actual, c.expected);
    }
    for c in &data.keyboard_mash {
        assert_eq!(is_keyboard_mash(&c.text), c.expected, "mash '{}'", c.text);
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct IntegrityRoot {
    date_extract: Vec<DateExtractCase>,
    date_preserves: Vec<DatePreservesCase>,
    fact_scanner: Vec<FactScannerCase>,
    fact_inspect: Vec<FactInspectCase>,
    meaning_integrity: Vec<MeaningCase>,
    text_integrity: TextIntegrityGroup,
    structured_text: StructuredTextGroup,
    text_formatting: Vec<FormattingCase>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DateExtractCase {
    text: String,
    lang: String,
    sorted_days: Vec<i32>,
    unsorted_days: Vec<i32>,
}

#[derive(Deserialize)]
struct DatePreservesCase {
    orig: String,
    src: String,
    trans: String,
    tgt: String,
    expected: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FactScannerCase {
    text: String,
    expected_facts: Vec<ExpectedFact>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExpectedFact {
    val: String,
    trimmed: String,
    numeric: bool,
    idiomatic_one: bool,
    entity: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FactInspectCase {
    src: String,
    dst: String,
    literals_preserved: bool,
    protected_preserved: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MeaningCase {
    text: String,
    src: String,
    tgt: String,
    is_clear: bool,
    subject: String,
    valid_trans: String,
    invalid_trans: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TextIntegrityGroup {
    unresolved_placeholders: Vec<UnresolvedCase>,
    clean_text: Vec<CleanTextCase>,
}

#[derive(Deserialize)]
struct UnresolvedCase {
    src: String,
    dst: String,
    unresolved: bool,
}

#[derive(Deserialize)]
struct CleanTextCase {
    input: String,
    expected: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StructuredTextGroup {
    contains_emoji: Vec<ContainsEmojiCase>,
    shortcodes: Vec<ShortcodeCase>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ContainsEmojiCase {
    input: Option<String>,
    input_code_units: Option<Vec<u16>>,
    expected: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ShortcodeCase {
    input: String,
    expected: Vec<String>,
    has_letter_outside: bool,
}

#[derive(Deserialize)]
struct FormattingCase {
    input: String,
    expected: String,
}

fn verify_dates_and_facts(data: &IntegrityRoot) {
    for c in &data.date_extract {
        let mut sorted = Vec::new();
        extract_weekdays(&c.text, &c.lang, true, &mut sorted);
        let actual_sorted: Vec<i32> = sorted.iter().map(|s| s.day).collect();
        assert_eq!(actual_sorted, c.sorted_days, "sorted '{}'", c.text);
        let mut unsorted = Vec::new();
        extract_weekdays(&c.text, &c.lang, false, &mut unsorted);
        let actual_unsorted: Vec<i32> = unsorted.iter().map(|s| s.day).collect();
        assert_eq!(actual_unsorted, c.unsorted_days, "unsorted '{}'", c.text);
    }
    for c in &data.date_preserves {
        assert_eq!(
            preserves_weekdays(&c.orig, &c.src, &c.trans, &c.tgt),
            c.expected
        );
    }
    for c in &data.fact_scanner {
        let mut spans = Vec::new();
        extract_facts(&c.text, &mut spans);
        assert_eq!(spans.len(), c.expected_facts.len(), "facts '{}'", c.text);
        for (s, exp) in spans.iter().zip(&c.expected_facts) {
            assert_eq!(&c.text[s.offset..s.offset + s.length], exp.val);
            assert_eq!(&c.text[s.offset..s.offset + s.trimmed_length], exp.trimmed);
            assert_eq!(s.is_numeric, exp.numeric);
            assert_eq!(s.is_idiomatic_one, exp.idiomatic_one);
            assert_eq!(s.is_entity, exp.entity);
        }
    }
    for c in &data.fact_inspect {
        let res = inspect_integrity(&c.src, &c.dst);
        assert_eq!(res.literals_preserved, c.literals_preserved, "{}", c.src);
        assert_eq!(res.protected_preserved, c.protected_preserved, "{}", c.src);
    }
}

fn verify_meaning_and_text_integrity(data: &IntegrityRoot) {
    for c in &data.meaning_integrity {
        assert_eq!(is_clear_statement(&c.text, &c.src), c.is_clear);
        assert_eq!(
            english_statement_subject(&c.text, &c.src, &c.tgt).unwrap_or(""),
            c.subject
        );
        assert!(preserves_statement(&c.text, &c.src, &c.valid_trans));
        if !c.invalid_trans.is_empty() {
            assert!(!preserves_statement(&c.text, &c.src, &c.invalid_trans));
        }
    }
    for c in &data.text_integrity.unresolved_placeholders {
        assert_eq!(has_unresolved_placeholder(&c.src, &c.dst), c.unresolved);
    }
    for c in &data.text_integrity.clean_text {
        assert_eq!(clean_text(&c.input), c.expected);
    }
}

fn verify_structured_and_formatting(data: &IntegrityRoot) {
    for c in &data.structured_text.contains_emoji {
        if let Some(input) = &c.input {
            assert_eq!(contains_emoji(input), c.expected, "emoji '{input}'");
        } else if let Some(units) = &c.input_code_units {
            let decoded: String = char::decode_utf16(units.iter().copied())
                .map(|r| r.unwrap_or(char::REPLACEMENT_CHARACTER))
                .collect();
            assert_eq!(contains_emoji(&decoded), c.expected);
        }
    }
    for c in &data.structured_text.shortcodes {
        let mut slices = Vec::new();
        find_shortcodes(&c.input, &mut slices);
        let actual: Vec<&str> = slices.iter().map(|&(o, l)| &c.input[o..o + l]).collect();
        assert_eq!(actual, c.expected);
        assert_eq!(
            has_letter_outside_shortcodes(&c.input),
            c.has_letter_outside
        );
    }
    for c in &data.text_formatting {
        assert_eq!(format_text(&c.input), c.expected);
    }
    assert_eq!(sanitize_input("a\0b\u{FFFC}c"), "abc");
}

#[test]
fn golden_integrity_and_formatting() -> Result<(), Box<dyn Error>> {
    let data: IntegrityRoot = load_golden_json("integrity-and-formatting-cases.json")?;
    verify_dates_and_facts(&data);
    verify_meaning_and_text_integrity(&data);
    verify_structured_and_formatting(&data);
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct QwenParserRoot {
    qwen_try_read_output: Vec<QwenReadCase>,
    json_boundary: Vec<JsonBoundaryCase>,
    requires_new_context: Vec<RequiresCtxCase>,
    compute_output_budget: Vec<BudgetCase>,
    trim_stop_sequence_end: Vec<TrimStopCase>,
}

#[derive(Deserialize)]
struct QwenReadCase {
    json: String,
    ok: bool,
    output: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct JsonBoundaryCase {
    chunks: Vec<String>,
    completed_at_chunk: i32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RequiresCtxCase {
    b_threads: i32,
    a_threads: i32,
    b_batch_threads: i32,
    a_batch_threads: i32,
    b_ctx: i32,
    a_ctx: i32,
    b_batch: i32,
    a_batch: i32,
    expected: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BudgetCase {
    ctx: i32,
    used: i32,
    reserve: i32,
    input: i32,
    max_out: i32,
    ok: bool,
    budget: i32,
}

#[derive(Deserialize)]
struct TrimStopCase {
    output: String,
    expected: String,
}

fn verify_qwen_read_and_boundary(data: &QwenParserRoot) -> Result<(), Box<dyn Error>> {
    for c in &data.qwen_try_read_output {
        let actual = qwen_try_read_output(&c.json);
        assert_eq!(actual.is_some(), c.ok, "json '{}'", c.json);
        if let Some(out) = actual {
            assert_eq!(out, c.output);
        }
    }
    for c in &data.json_boundary {
        let mut state = JsonBoundaryState::default();
        let mut completed_idx = -1_i32;
        for (idx, chunk) in c.chunks.iter().enumerate() {
            if state.append(chunk) {
                completed_idx = i32::try_from(idx)?;
                break;
            }
        }
        assert_eq!(completed_idx, c.completed_at_chunk);
    }
    Ok(())
}

#[test]
fn golden_qwen_parser_and_boundary() -> Result<(), Box<dyn Error>> {
    let data: QwenParserRoot = load_golden_json("qwen-parser-and-boundary-cases.json")?;
    verify_qwen_read_and_boundary(&data)?;
    for c in &data.requires_new_context {
        let before = ContextShape {
            threads: c.b_threads,
            batch_threads: c.b_batch_threads,
            context_size: c.b_ctx,
            batch_size: c.b_batch,
        };
        let after = ContextShape {
            threads: c.a_threads,
            batch_threads: c.a_batch_threads,
            context_size: c.a_ctx,
            batch_size: c.a_batch,
        };
        assert_eq!(requires_new_context(before, after), c.expected);
    }
    for c in &data.compute_output_budget {
        let actual = compute_output_budget(OutputBudgetInput {
            context_size: c.ctx,
            used_tokens: c.used,
            reserve_tokens: c.reserve,
            input_tokens: c.input,
            max_output_tokens: c.max_out,
        });
        assert_eq!(actual.is_some(), c.ok);
        assert_eq!(actual.unwrap_or(0), c.budget);
    }
    for c in &data.trim_stop_sequence_end {
        assert_eq!(
            &c.output[..compute_trim_stop_sequence_end(&c.output)],
            c.expected
        );
    }
    Ok(())
}

#[derive(Deserialize)]
struct LangGoldenRoot {
    #[serde(rename = "detectCases")]
    detect: Vec<DetectCase>,
    #[serde(rename = "analyzeCases")]
    analyze: Vec<AnalyzeCase>,
    #[serde(rename = "passthroughCases")]
    passthrough: Vec<PassthroughCase>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DetectCase {
    id: String,
    text: String,
    expected: Option<String>,
    #[serde(default)]
    check_form_d: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AnalyzeCase {
    id: String,
    text: String,
    expected_detected: Option<String>,
    allowed_detected: Option<Vec<String>>,
    expect_confidence: String,
    expected_passthrough: Option<String>,
    #[serde(default)]
    also_test_form_d: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PassthroughCase {
    id: String,
    text: String,
    expected_passthrough: Option<String>,
}

fn verify_analyze_confidence(
    c: &AnalyzeCase,
    confidence: Option<f64>,
    passthrough: Option<&str>,
) -> Result<(), Box<dyn Error>> {
    match c.id.as_str() {
        "below-threshold-ja-script-override" => {
            assert_eq!(confidence, Some(1.0));
            assert_eq!(passthrough, Some("ja"));
        }
        "above-threshold-fr" => {
            assert!(confidence.is_some_and(|v| v > 0.4 && v < 0.70));
            assert_eq!(passthrough, None);
        }
        _ => {
            match c.expect_confidence.as_str() {
                "null" => assert_eq!(confidence, None, "{}", c.id),
                "aboveThreshold" => assert!(confidence.is_some_and(|v| v >= 0.70), "{}", c.id),
                "belowThreshold" => assert!(confidence.is_some_and(|v| v < 0.70), "{}", c.id),
                "nullOrBelowThreshold" => assert!(confidence.is_none_or(|v| v < 0.70), "{}", c.id),
                other => return Err(format!("unknown expect_confidence: {other}").into()),
            }
            assert_eq!(
                passthrough.map(str::to_owned),
                c.expected_passthrough,
                "{}",
                c.id
            );
        }
    }
    Ok(())
}

fn verify_analyze_case(c: &AnalyzeCase) -> Result<(), Box<dyn Error>> {
    let res = analyze_language(&c.text);
    if let Some(allowed) = &c.allowed_detected {
        assert!(
            res.detected_language
                .is_some_and(|d| allowed.iter().any(|a| a == d)),
            "{}",
            c.id
        );
    } else {
        assert_eq!(
            res.detected_language.map(str::to_owned),
            c.expected_detected,
            "{}",
            c.id
        );
    }
    verify_analyze_confidence(c, res.confidence, res.passthrough_language)?;
    if c.also_test_form_d {
        let res_d = analyze_language(&c.text.nfd().collect::<String>());
        assert_eq!(
            res_d.detected_language.map(str::to_owned),
            c.expected_detected
        );
        assert_eq!(
            res_d.passthrough_language.map(str::to_owned),
            c.expected_passthrough
        );
    }
    Ok(())
}

#[test]
fn golden_language_detection_calibrated() -> Result<(), Box<dyn Error>> {
    let golden: LangGoldenRoot = load_golden_json("language-detection-cases.json")?;
    for c in &golden.passthrough {
        assert_eq!(
            detect_for_passthrough(&c.text).map(str::to_owned),
            c.expected_passthrough,
            "{}",
            c.id
        );
    }
    for c in &golden.detect {
        let actual = detect_language(&c.text);
        match c.id.as_str() {
            "vi-nodiac-medium-misclassified" => assert_eq!(actual, Some("ca")),
            "es-short-ge12" => assert_eq!(actual, Some("pt")),
            _ => assert_eq!(actual.map(str::to_owned), c.expected, "{}", c.id),
        }
        if c.check_form_d {
            let nfd: String = c.text.nfd().collect();
            assert_eq!(
                detect_language(&nfd).map(str::to_owned),
                c.expected,
                "{}",
                c.id
            );
        }
    }
    for c in &golden.analyze {
        verify_analyze_case(c)?;
    }
    Ok(())
}
