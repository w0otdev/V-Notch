//! Differential integration tests validating `vnotch-core::spotlight` against all 6 M09 golden datasets.
#![forbid(unsafe_code)]

use serde_json::Value;
use vnotch_core::spotlight::{
    AiProvider, AiUsageSnapshot, AppSearchIndex, LayoutMargins, LocaleNumberFormat,
    PresentationFlags, PresentationInput, SpotlightResultKind, SpotlightSearchItem,
    SseDecodedEvent, SseStreamDecoder, VisibilityFlags, WSearchSqlRequest, build_wsearch_query_sql,
    calculate_entrance_size, compute_preference_score, extract_fallback_len, extract_response_text,
    format_model_name, has_valid_folder_syntax, is_explicit_path, is_file_name_query,
    is_known_system_target, is_path_under_folder, normalize_wsearch_result_path,
    parse_sse_data_line, requires_system_confirmation, resolve_measure_width, resolve_presentation,
    resolve_provider_error, resolve_stream_error, sanitize_wsearch_query,
    score_item_with_presentation, should_include, should_search, try_evaluate_calculator,
    try_evaluate_canonical,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn jstr<'a>(val: &'a Value, key: &str) -> Result<&'a str, String> {
    val[key]
        .as_str()
        .ok_or_else(|| format!("missing string key '{key}'"))
}

fn jarr<'a>(val: &'a Value, key: &str) -> Result<&'a Vec<Value>, String> {
    val[key]
        .as_array()
        .ok_or_else(|| format!("missing array key '{key}'"))
}

fn jf64(val: &Value, key: &str) -> Result<f64, String> {
    val[key]
        .as_f64()
        .ok_or_else(|| format!("missing f64 key '{key}'"))
}

fn ji32(val: &Value, key: &str) -> Result<i32, String> {
    val[key]
        .as_i64()
        .and_then(|v| i32::try_from(v).ok())
        .ok_or_else(|| format!("missing i32 key '{key}'"))
}

fn jbool(val: &Value, key: &str) -> Result<bool, String> {
    val[key]
        .as_bool()
        .ok_or_else(|| format!("missing bool key '{key}'"))
}

fn load_golden(name: &str) -> Result<Value, Box<dyn std::error::Error>> {
    let manifest_dir = env!("CARGO_MANIFEST_DIR");
    let path = format!("{manifest_dir}/../../../Tests/golden/m09-spotlight/{name}");
    let raw = std::fs::read_to_string(&path)?;
    Ok(serde_json::from_str(&raw)?)
}

fn parse_kind(raw: &str) -> Result<SpotlightResultKind, String> {
    match raw {
        "Application" => Ok(SpotlightResultKind::Application),
        "File" => Ok(SpotlightResultKind::File),
        "Folder" => Ok(SpotlightResultKind::Folder),
        "Calculation" => Ok(SpotlightResultKind::Calculation),
        "Settings" => Ok(SpotlightResultKind::Settings),
        "SystemAction" => Ok(SpotlightResultKind::SystemAction),
        _ => Err(format!("unknown kind '{raw}'")),
    }
}

fn assert_near(actual: f64, expected: f64, tol: f64, label: &str) {
    let diff = (actual - expected).abs();
    assert!(
        diff <= tol,
        "{label}: expected {expected}, got {actual} (diff {diff})"
    );
}

#[test]
fn golden_calculator_cases_match_baseline() -> TestResult {
    let doc = load_golden("calculator-cases.json")?;
    let locale = LocaleNumberFormat::default();
    for item in jarr(&doc, "validCases")? {
        let query = jstr(item, "query")?;
        let expected_val = jf64(item, "expectedValue")?;
        let expected_disp = jstr(item, "expectedDisplay")?;
        let res = try_evaluate_calculator(query, &locale)
            .ok_or_else(|| format!("expected valid calc for '{query}'"))?;
        assert_near(res.value, expected_val, 1e-10, query);
        assert_eq!(res.display, expected_disp, "query={query}");
    }
    for item in jarr(&doc, "invalidCases")? {
        let query = jstr(item, "query")?;
        assert!(
            try_evaluate_canonical(query).is_none(),
            "expected invalid calc for '{query}'"
        );
    }
    Ok(())
}

#[test]
fn golden_layout_and_prefs_cases_match_baseline() -> TestResult {
    let doc = load_golden("layout-and-prefs-cases.json")?;
    verify_layout_cases(&doc)?;
    verify_prefs_cases(&doc)?;
    Ok(())
}

fn verify_layout_cases(doc: &Value) -> TestResult {
    for c in jarr(doc, "resolveMeasureWidthCases")? {
        let actual_w = c["actualWidth"].as_f64().unwrap_or(f64::NAN);
        let config_w = c["configuredWidth"].as_f64().unwrap_or(f64::INFINITY);
        assert_near(
            resolve_measure_width(actual_w, config_w),
            jf64(c, "expected")?,
            1e-6,
            "resolve_measure_width",
        );
    }
    for c in jarr(doc, "entranceSizeCases")? {
        let (w, h) = calculate_entrance_size(
            jf64(c, "measureWidth")?,
            jf64(c, "desiredHeight")?,
            jf64(c, "actualHeight")?,
            LayoutMargins {
                left: jf64(c, "left")?,
                top: jf64(c, "top")?,
                right: jf64(c, "right")?,
                bottom: jf64(c, "bottom")?,
            },
        );
        assert_near(w, jf64(c, "expectedWidth")?, 1e-6, "entranceWidth");
        assert_near(h, jf64(c, "expectedHeight")?, 1e-6, "entranceHeight");
    }
    Ok(())
}

fn verify_prefs_cases(doc: &Value) -> TestResult {
    for c in jarr(doc, "prefsScoreCases")? {
        let actual = compute_preference_score(
            jf64(c, "baseScore")?,
            jstr(c, "query")?,
            jstr(c, "alias")?,
            jbool(c, "pinned")?,
        );
        assert_near(actual, jf64(c, "expected")?, 1e-6, "prefsScore");
    }
    for c in jarr(doc, "folderSyntaxCases")? {
        let folder = jstr(c, "folder")?;
        assert_eq!(has_valid_folder_syntax(folder), jbool(c, "expected")?);
    }
    for c in jarr(doc, "pathUnderFolderCases")? {
        let actual = is_path_under_folder(jstr(c, "path")?, jstr(c, "folder")?);
        assert_eq!(actual, jbool(c, "expected")?);
    }
    Ok(())
}

#[test]
fn golden_ranking_and_app_index_cases_match_baseline() -> TestResult {
    let doc = load_golden("ranking-and-app-index-cases.json")?;
    verify_ranker_cases(&doc)?;
    verify_app_index_cases(&doc)
}

fn verify_ranker_cases(doc: &Value) -> TestResult {
    for c in jarr(doc, "rankerCases")? {
        let item = SpotlightSearchItem::new(
            jstr(c, "id")?,
            parse_kind(jstr(c, "kind")?)?,
            jstr(c, "title")?,
            jstr(c, "target")?,
        )
        .with_subtitle(jstr(c, "subtitle")?);
        let actual = score_item_with_presentation(&item, jstr(c, "query")?);
        assert_near(actual, jf64(c, "expectedScore")?, 1e-6, jstr(c, "name")?);
    }
    Ok(())
}

fn build_app_index_fixture() -> AppSearchIndex {
    let catalog = vec![
        SpotlightSearchItem::new(
            "app:decode",
            SpotlightResultKind::Application,
            "DeCode Helper",
            r"C:\Tools\decode.exe",
        ),
        SpotlightSearchItem::new(
            "app:codex",
            SpotlightResultKind::Application,
            "Codex Studio",
            r"C:\Tools\codex.exe",
        ),
        SpotlightSearchItem::new(
            "app:vscode",
            SpotlightResultKind::Application,
            "Visual Studio Code",
            r"C:\Programs\Code.exe",
        ),
        SpotlightSearchItem::new(
            "app:notepad",
            SpotlightResultKind::Application,
            "Notepad",
            r"C:\Windows\System32\notepad.exe",
        ),
    ];
    AppSearchIndex::new(catalog)
}

fn verify_app_index_cases(doc: &Value) -> TestResult {
    let index = build_app_index_fixture();
    for c in jarr(doc, "appIndexCases")? {
        let limit = usize::try_from(ji32(c, "limit")?)?;
        let found = index.search(jstr(c, "query")?, limit);
        let ids: Vec<&str> = found.iter().map(|i| i.id.as_str()).collect();
        let expected: Vec<&str> = jarr(c, "expectedOrderedIds")?
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert_eq!(ids, expected);
    }
    Ok(())
}

#[test]
fn golden_visibility_and_catalog_cases_match_baseline() -> TestResult {
    let doc = load_golden("visibility-and-catalog-cases.json")?;
    for c in jarr(&doc, "explicitPathCases")? {
        assert_eq!(is_explicit_path(jstr(c, "query")?), jbool(c, "expected")?);
    }
    for c in jarr(&doc, "shouldSearchCases")? {
        assert_eq!(should_search(jstr(c, "query")?), jbool(c, "expected")?);
    }
    for c in jarr(&doc, "fileNameQueryCases")? {
        assert_eq!(is_file_name_query(jstr(c, "query")?), jbool(c, "expected")?);
    }
    for c in jarr(&doc, "shouldIncludeCases")? {
        let kind = parse_kind(jstr(c, "kind")?)?;
        let actual = should_include(
            jstr(c, "target")?,
            jstr(c, "query")?,
            VisibilityFlags {
                is_folder: kind == SpotlightResultKind::Folder,
                is_under_hidden_root: false,
            },
        );
        assert_eq!(actual, jbool(c, "expected")?, "{}", jstr(c, "name")?);
    }
    verify_catalog_cases(&doc)
}

fn verify_catalog_cases(doc: &Value) -> TestResult {
    for c in jarr(doc, "systemCatalogCases")? {
        let kind = parse_kind(jstr(c, "kind")?)?;
        let target = jstr(c, "target")?;
        assert_eq!(is_known_system_target(kind, target), jbool(c, "known")?);
        assert_eq!(
            requires_system_confirmation(kind, target),
            jbool(c, "requiresConfirm")?
        );
    }
    for c in jarr(doc, "systemCatalogNativeCases")? {
        let kw = jstr(c, "keywords")?;
        let expected = usize::try_from(ji32(c, "expectedFallbackLen")?)?;
        assert_eq!(extract_fallback_len(kw), expected);
    }
    let pres = resolve_presentation(
        PresentationInput {
            kind: SpotlightResultKind::Settings,
            title: "Display",
            subtitle: "Settings",
            target: "ms-settings:display",
        },
        PresentationFlags::default(),
    );
    assert_eq!(pres.glyph, "\u{E713}");
    Ok(())
}

#[test]
fn golden_windows_search_cases_match_baseline() -> TestResult {
    let doc = load_golden("windows-search-cases.json")?;
    for c in jarr(&doc, "sanitizeCases")? {
        assert_eq!(
            sanitize_wsearch_query(jstr(c, "input")?),
            jstr(c, "expected")?
        );
    }
    for c in jarr(&doc, "normalizePathCases")? {
        assert_eq!(
            normalize_wsearch_result_path(jstr(c, "input")?),
            jstr(c, "expected")?
        );
    }
    for c in jarr(&doc, "buildSqlCases")? {
        let sql = build_wsearch_query_sql(WSearchSqlRequest {
            sanitized: jstr(c, "sanitized")?,
            original: jstr(c, "original")?,
            scope: jstr(c, "scope")?,
            is_explicit_path: jbool(c, "isExplicitPath")?,
            fetch: ji32(c, "fetch")?,
        })?;
        assert_eq!(sql, jstr(c, "expectedSql")?, "{}", jstr(c, "name")?);
    }
    for c in jarr(&doc, "invalidBuildSqlScopeCases")? {
        let err = build_wsearch_query_sql(WSearchSqlRequest {
            sanitized: "notes",
            original: "notes",
            scope: jstr(c, "scope")?,
            is_explicit_path: false,
            fetch: 10,
        });
        assert!(err.is_err(), "expected err for {}", jstr(c, "name")?);
    }
    Ok(())
}

#[test]
fn golden_ai_cases_match_baseline() -> TestResult {
    let doc = load_golden("ai-sse-and-response-cases.json")?;
    verify_ai_sse_cases(&doc)?;
    verify_ai_response_and_errors(&doc)
}

fn verify_ai_sse_cases(doc: &Value) -> TestResult {
    for c in jarr(doc, "sseDataLineCases")? {
        let line = jstr(c, "line")?;
        let parsed = parse_sse_data_line(line);
        assert_eq!(parsed.is_data, jbool(c, "isData")?);
        assert_eq!(parsed.is_done, jbool(c, "isDone")?);
        if parsed.is_data {
            let slice = &line[parsed.payload_offset..parsed.payload_offset + parsed.payload_len];
            assert_eq!(slice, jstr(c, "payload")?);
        }
    }
    for c in jarr(doc, "sseStreams")? {
        verify_single_sse_stream(c)?;
    }
    Ok(())
}

fn verify_single_sse_stream(c: &Value) -> TestResult {
    let provider = AiProvider::parse(jstr(c, "provider")?)
        .ok_or_else(|| format!("unknown provider '{}'", jstr(c, "provider").unwrap_or("")))?;
    let mut decoder = SseStreamDecoder::new(provider, AiUsageSnapshot::default());
    let mut events = Vec::new();
    decoder.feed_bytes(jstr(c, "rawSse")?.as_bytes(), &mut events)?;
    decoder.finish(&mut events)?;
    let deltas: Vec<&str> = events
        .iter()
        .filter_map(|e| {
            if let SseDecodedEvent::Delta(d) = e {
                Some(d.as_str())
            } else {
                None
            }
        })
        .collect();
    let expected: Vec<&str> = jarr(c, "expectedDeltas")?
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert_eq!(deltas, expected, "{}", jstr(c, "name")?);
    let last_tokens = events.iter().rev().find_map(|e| {
        if let SseDecodedEvent::Usage(u) = e {
            u.tokens
        } else {
            None
        }
    });
    assert_eq!(last_tokens, c["expectedTokens"].as_i64());
    Ok(())
}

fn verify_ai_response_and_errors(doc: &Value) -> TestResult {
    for c in jarr(doc, "responseExtractorCases")? {
        let provider = AiProvider::from_kind_i32(ji32(c, "providerKind")?);
        let actual = extract_response_text(jstr(c, "json")?, provider);
        if jbool(c, "expectedOk")? {
            assert_eq!(actual.as_deref(), Some(jstr(c, "expectedText")?));
        } else {
            assert!(actual.is_none());
        }
    }
    for c in jarr(doc, "modelNameCases")? {
        assert_eq!(
            format_model_name(jstr(c, "model")?, jstr(c, "provider")?),
            jstr(c, "expected")?
        );
    }
    for c in jarr(doc, "providerErrorCases")? {
        let (key, diag) = resolve_provider_error(ji32(c, "code")?, jbool(c, "streaming")?);
        assert_eq!(key, jstr(c, "expectedKey")?);
        assert_eq!(diag, jstr(c, "expectedDiag")?);
    }
    for c in jarr(doc, "streamErrorCases")? {
        let (key, diag) = resolve_stream_error(jstr(c, "label")?, ji32(c, "code")?);
        assert_eq!(key, jstr(c, "expectedKey")?);
        assert_eq!(diag, jstr(c, "expectedDiag")?);
    }
    Ok(())
}
