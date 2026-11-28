//! Differential & golden tests for M08 clipboard comparing Rust core vs `Tests/golden/m08-clipboard/`.

use std::error::Error;
use std::fmt::Write as _;
use std::net::IpAddr;
use std::path::PathBuf;

use serde::Deserialize;
use vnotch_core::clipboard::blob::{
    build_public_blob_nonce_aad, compute_public_blob_geometry, validate_encrypted_attachment_length,
};
use vnotch_core::clipboard::classifier::{
    classify_group_names, detect_kind, is_image_path, try_extract_hex_color, try_parse_color,
};
use vnotch_core::clipboard::index::{
    ClipboardIndex, SearchEvalInput, SearchMatchOutcome, evaluate_entry_search, fnv1a_64,
    parse_category_filter, tokenize_query,
};
use vnotch_core::clipboard::model::{
    ClipboardCapture, ClipboardEntry, ClipboardKind, ClipboardLabel, EntryId, UtcTicks,
};
use vnotch_core::clipboard::selection::{
    LassoRangeInput, SelectActionInput, clamp_include_range, compute_lasso_range,
    compute_scroll_speed, filter_ordered_indices, merge_optimistic_order, resolve_select_action,
};
use vnotch_core::clipboard::sensitive::{analyze, analyze_utf16, is_sensitive_file_name};
use vnotch_core::clipboard::ssrf::{
    extract_download_url_image, extract_html_img_src, extract_source_url, is_blocked_device_path,
    is_public_ip_bytes, strip_html_fragment_tags, validate_data_uri_image,
};
use vnotch_core::clipboard::vault::{try_copy_passcode_digits, try_copy_passcode_digits_u16};

type TestResult = Result<(), Box<dyn Error>>;

fn golden_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("..")
        .join("Tests")
        .join("golden")
        .join("m08-clipboard")
        .join(name)
}

fn load_golden<T: serde::de::DeserializeOwned>(name: &str) -> Result<T, Box<dyn Error>> {
    let raw = std::fs::read_to_string(golden_path(name))?;
    Ok(serde_json::from_str(&raw)?)
}

fn decode_hex(s: &str) -> Result<Vec<u8>, Box<dyn Error>> {
    assert_eq!(s.len() % 2, 0);
    s.as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| Ok(u8::from_str_radix(std::str::from_utf8(pair)?, 16)?))
        .collect()
}

fn encode_hex_upper(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        let _ = write!(out, "{b:02X}");
    }
    out
}

// ---------------------------------------------------------------------------
// 1. classifier-cases.json
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClassifierGolden {
    #[serde(rename = "detectCases")]
    detect: Vec<DetectCase>,
    #[serde(rename = "parseColorCases")]
    parse_color: Vec<ParseColorCase>,
    #[serde(rename = "extractHexColorCases")]
    extract_hex_color: Vec<ExtractHexColorCase>,
    #[serde(rename = "imagePathCases")]
    image_path: Vec<ImagePathCase>,
    #[serde(rename = "groupClassifyCases")]
    group_classify: Vec<GroupClassifyCase>,
    #[serde(rename = "secretFilenameCases")]
    secret_filename: Vec<SecretFilenameCase>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DetectCase {
    name: String,
    text: String,
    file_paths: Vec<String>,
    has_image_png: bool,
    expected_kind: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ParseColorCase {
    input: String,
    expected_ok: bool,
    expected_argb_hex: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExtractHexColorCase {
    input: String,
    expected_ok: bool,
    expected_hex: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ImagePathCase {
    path: String,
    expected: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GroupClassifyCase {
    text: String,
    expected_groups: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SecretFilenameCase {
    path: String,
    expected: bool,
}

#[cfg_attr(miri, ignore)]
#[test]
fn golden_classifier_matches_baseline() -> TestResult {
    let data: ClassifierGolden = load_golden("classifier-cases.json")?;
    for c in &data.detect {
        let cap = ClipboardCapture {
            text: c.text.clone(),
            file_paths: c.file_paths.clone(),
            image_png: c.has_image_png.then(|| vec![1, 2, 3]),
            ..ClipboardCapture::default()
        };
        assert_eq!(
            format!("{:?}", detect_kind(&cap)),
            c.expected_kind,
            "{}",
            c.name
        );
    }
    for c in &data.parse_color {
        let got = try_parse_color(&c.input);
        assert_eq!(got.is_some(), c.expected_ok, "{:?}", c.input);
        assert_eq!(format!("{:08X}", got.unwrap_or(0)), c.expected_argb_hex);
    }
    verify_classifier_tokens(&data);
    Ok(())
}

fn verify_classifier_tokens(data: &ClassifierGolden) {
    for c in &data.extract_hex_color {
        let got = try_extract_hex_color(&c.input);
        assert_eq!(got.is_some(), c.expected_ok, "{:?}", c.input);
        assert_eq!(got.unwrap_or_default(), c.expected_hex);
    }
    for c in &data.image_path {
        assert_eq!(is_image_path(&c.path), c.expected, "{:?}", c.path);
    }
    for c in &data.group_classify {
        assert_eq!(
            classify_group_names(&c.text),
            c.expected_groups,
            "{:?}",
            c.text
        );
    }
    for c in &data.secret_filename {
        assert_eq!(is_sensitive_file_name(&c.path), c.expected, "{:?}", c.path);
    }
}

// ---------------------------------------------------------------------------
// 2. index-search-cases.json
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct IndexSearchGolden {
    fnv1a_hash_vectors: Vec<FnvVector>,
    index_entries: Vec<IndexEntryRow>,
    search_batch_entries: Vec<SearchBatchEntry>,
    search_batch_labels: Vec<SearchLabelRow>,
    search_batch_cases: Vec<SearchBatchCase>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FnvVector {
    ascii: String,
    expected_hex: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct IndexEntryRow {
    key: String,
    id: String,
    fingerprint: String,
    ticks: i64,
    personal: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(
    clippy::struct_excessive_bools,
    reason = "Golden test fixture JSON schema"
)]
struct SearchBatchEntry {
    title: String,
    preview: String,
    source: String,
    full_text: String,
    groups: Vec<String>,
    kind: i32,
    personal: bool,
    archived: bool,
    pinned: bool,
    sensitive: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SearchLabelRow {
    id: String,
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SearchBatchCase {
    name: String,
    query: String,
    category: String,
    personal: bool,
    expected_matches: Vec<i32>,
}

#[cfg_attr(miri, ignore)]
#[test]
fn golden_index_and_search_matches_baseline() -> TestResult {
    let data: IndexSearchGolden = load_golden("index-search-cases.json")?;
    for v in &data.fnv1a_hash_vectors {
        assert_eq!(
            format!("{:016X}", fnv1a_64(v.ascii.as_bytes())),
            v.expected_hex
        );
    }
    verify_index_rows(&data.index_entries)?;
    verify_search_batch(&data)
}

fn verify_index_rows(rows: &[IndexEntryRow]) -> TestResult {
    let mut idx = ClipboardIndex::new();
    for row in rows {
        let id: EntryId = row.id.parse()?;
        idx.put(ClipboardEntry {
            id,
            fingerprint: row.fingerprint.clone(),
            copied_utc: UtcTicks(row.ticks),
            is_personal: row.personal,
            ..ClipboardEntry::default()
        });
        assert_eq!(
            idx.get(id).map(|e| e.copied_utc.0),
            Some(row.ticks),
            "row {}",
            row.key
        );
    }
    assert_eq!(
        idx.find_duplicate("fp-alpha", false)
            .map(|e| e.id.to_d_string()),
        Some("00000000-0000-0000-0000-000000000002".to_owned())
    );
    assert_eq!(
        idx.find_duplicate("fp-alpha", true)
            .map(|e| e.id.to_d_string()),
        Some("00000000-0000-0000-0000-000000000003".to_owned())
    );
    let _ = idx.remove("00000000-0000-0000-0000-000000000002".parse()?);
    assert_eq!(
        idx.find_duplicate("fp-alpha", false)
            .map(|e| e.id.to_d_string()),
        Some("00000000-0000-0000-0000-000000000001".to_owned())
    );
    Ok(())
}

fn build_search_entries(
    rows: &[SearchBatchEntry],
) -> Result<Vec<(ClipboardEntry, String)>, Box<dyn Error>> {
    rows.iter()
        .enumerate()
        .map(|(i, e)| {
            Ok((
                ClipboardEntry {
                    id: EntryId::from_u64_pair(i as u64 + 1, 0),
                    kind: ClipboardKind::try_from(e.kind)?,
                    title: e.title.clone(),
                    preview: e.preview.clone(),
                    source_app: e.source.clone(),
                    groups: e.groups.clone(),
                    is_personal: e.personal,
                    is_archived: e.archived,
                    is_pinned: e.pinned,
                    is_sensitive: e.sensitive,
                    ..ClipboardEntry::default()
                },
                e.full_text.clone(),
            ))
        })
        .collect()
}

fn verify_search_batch(data: &IndexSearchGolden) -> TestResult {
    let labels: Vec<ClipboardLabel> = data
        .search_batch_labels
        .iter()
        .map(|l| ClipboardLabel {
            id: l.id.clone(),
            name: l.name.clone(),
        })
        .collect();
    let entries = build_search_entries(&data.search_batch_entries)?;
    for c in &data.search_batch_cases {
        let tokens = tokenize_query(&c.query);
        let cat_filter = parse_category_filter(&c.category);
        let actual: Vec<i32> = entries
            .iter()
            .map(|(entry, full_text)| {
                eval_case(entry, full_text, &labels, (&tokens, c, cat_filter))
            })
            .collect();
        assert_eq!(actual, c.expected_matches, "search case {}", c.name);
    }
    Ok(())
}

fn eval_case(
    entry: &ClipboardEntry,
    full_text: &str,
    labels: &[ClipboardLabel],
    query_ctx: (
        &[&str],
        &SearchBatchCase,
        vnotch_core::clipboard::index::CategoryFilter,
    ),
) -> i32 {
    let (tokens, c, category_filter) = query_ctx;
    let first = evaluate_entry_search(&SearchEvalInput {
        entry,
        full_text: None,
        labels,
        tokens,
        category: &c.category,
        category_filter,
        personal: c.personal,
    });
    let final_out = match first {
        SearchMatchOutcome::NeedsFullText => evaluate_entry_search(&SearchEvalInput {
            entry,
            full_text: Some(full_text),
            labels,
            tokens,
            category: &c.category,
            category_filter,
            personal: c.personal,
        }),
        other => other,
    };
    i32::from(matches!(final_out, SearchMatchOutcome::Match))
}

// ---------------------------------------------------------------------------
// 3. passcode-blob-cases.json
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PasscodeBlobGolden {
    #[serde(rename = "passcodeCases")]
    passcode: Vec<PasscodeCase>,
    #[serde(rename = "blobNonceAadCases")]
    blob_nonce_aad: Vec<BlobNonceAadCase>,
    #[serde(rename = "blobGeometryCases")]
    blob_geometry: Vec<BlobGeometryCase>,
    #[serde(rename = "vaultAttachmentLengthCases")]
    vault_attachment_length: Vec<VaultAttachmentLenCase>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PasscodeCase {
    pin: String,
    expected_valid: bool,
    expected_ascii_bytes: Vec<u8>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BlobNonceAadCase {
    stream_id_hex: String,
    chunk_index: u64,
    plain_len: i32,
    is_final: bool,
    expected_nonce_hex: String,
    expected_aad_hex: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BlobGeometryCase {
    file_len: i64,
    expected_total_chunks: i64,
    expected_last_plain_len: i32,
    expected_plain_length: i64,
    expected_error_kind: i32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VaultAttachmentLenCase {
    plain_length: i64,
    stream_length: i64,
    chunk_size: i32,
    expected_valid: bool,
}

#[cfg_attr(miri, ignore)]
#[test]
fn golden_passcode_and_blob_matches_baseline() -> TestResult {
    let data: PasscodeBlobGolden = load_golden("passcode-blob-cases.json")?;
    for c in &data.passcode {
        let mut digits = [0u8; 6];
        assert_eq!(
            try_copy_passcode_digits(&c.pin, &mut digits),
            c.expected_valid
        );
        assert_eq!(digits.to_vec(), c.expected_ascii_bytes);
        let u16_pin: Vec<u16> = c.pin.encode_utf16().collect();
        let mut digits_u16 = [0u8; 6];
        assert_eq!(
            try_copy_passcode_digits_u16(&u16_pin, &mut digits_u16),
            c.expected_valid
        );
        assert_eq!(digits_u16.to_vec(), c.expected_ascii_bytes);
    }
    verify_blob_and_vault_golden(&data)
}

fn verify_blob_and_vault_golden(data: &PasscodeBlobGolden) -> TestResult {
    for c in &data.blob_nonce_aad {
        let sid: [u8; 12] = decode_hex(&c.stream_id_hex)?
            .try_into()
            .map_err(|_| "len")?;
        let (nonce, aad) =
            build_public_blob_nonce_aad(&sid, c.chunk_index, c.plain_len, c.is_final);
        assert_eq!(encode_hex_upper(&nonce), c.expected_nonce_hex);
        assert_eq!(encode_hex_upper(&aad), c.expected_aad_hex);
    }
    for c in &data.blob_geometry {
        let geo = compute_public_blob_geometry(c.file_len);
        assert_eq!(geo.error_kind, c.expected_error_kind);
        assert_eq!(geo.total_chunks, c.expected_total_chunks);
        assert_eq!(geo.last_plain_len, c.expected_last_plain_len);
        assert_eq!(geo.plain_length, c.expected_plain_length);
    }
    for c in &data.vault_attachment_length {
        assert_eq!(
            validate_encrypted_attachment_length(c.plain_length, c.stream_length, c.chunk_size),
            c.expected_valid
        );
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// 4. selection-model-cases.json
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SelectionModelGolden {
    #[serde(rename = "clampRangeCases")]
    clamp_range: Vec<ClampRangeCase>,
    #[serde(rename = "resolveActionCases")]
    resolve_action: Vec<ResolveActionCase>,
    #[serde(rename = "scrollSpeedCases")]
    scroll_speed: Vec<ScrollSpeedCase>,
    #[serde(rename = "lassoRangeCases")]
    lasso_range: Vec<LassoRangeCase>,
    #[serde(rename = "filterOrderedCases")]
    filter_ordered: Vec<FilterOrderedCase>,
    #[serde(rename = "mergeOptimisticCases")]
    merge_optimistic: Vec<MergeOptimisticCase>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClampRangeCase {
    item_count: i32,
    first: i32,
    last: i32,
    expected_start: i32,
    expected_end: i32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(
    clippy::struct_excessive_bools,
    reason = "Golden test fixture JSON schema"
)]
struct ResolveActionCase {
    shift: bool,
    has_anchor: bool,
    anchor_index: i32,
    item_index: i32,
    control: bool,
    already_in_targets: bool,
    expected_action: i32,
    expected_start: i32,
    expected_end: i32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ScrollSpeedCase {
    x: f64,
    width: f64,
    expected_speed: f64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LassoRangeCase {
    name: String,
    card_count: i32,
    ref_index: i32,
    container_width: f64,
    margin_left: f64,
    margin_right: f64,
    origin_x: f64,
    origin_y: f64,
    container_height: f64,
    scroll_offset: f64,
    rect_left: f64,
    rect_top: f64,
    rect_right: f64,
    rect_bottom: f64,
    row_top: f64,
    row_bottom: f64,
    swept: bool,
    expected_first: i32,
    expected_last: i32,
    expected_hits_row: bool,
    expected_expand_vertical: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FilterOrderedCase {
    selected_indices: Vec<i32>,
    card_count: i32,
    expected: Vec<i32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MergeOptimisticCase {
    desired_count: i32,
    optimistic_to_desired: Vec<i32>,
    expected: Vec<i32>,
}

#[cfg_attr(miri, ignore)]
#[test]
fn golden_selection_model_matches_baseline() -> TestResult {
    let data: SelectionModelGolden = load_golden("selection-model-cases.json")?;
    for c in &data.clamp_range {
        assert_eq!(
            clamp_include_range(c.item_count, c.first, c.last),
            (c.expected_start, c.expected_end)
        );
    }
    for c in &data.resolve_action {
        let got = resolve_select_action(SelectActionInput {
            shift: c.shift,
            has_anchor: c.has_anchor,
            anchor_index: c.anchor_index,
            item_index: c.item_index,
            control: c.control,
            already_in_targets: c.already_in_targets,
        });
        assert_eq!(
            (got.action as i32, got.start, got.end),
            (c.expected_action, c.expected_start, c.expected_end)
        );
    }
    for c in &data.scroll_speed {
        assert!((compute_scroll_speed(c.x, c.width) - c.expected_speed).abs() < 1e-9);
    }
    verify_lasso_and_order(&data)
}

fn verify_lasso_and_order(data: &SelectionModelGolden) -> TestResult {
    for c in &data.lasso_range {
        let got = compute_lasso_range(lasso_input_from(c));
        assert_eq!(
            (got.first, got.last, got.hits_row, got.expand_vertical),
            (
                c.expected_first,
                c.expected_last,
                c.expected_hits_row,
                c.expected_expand_vertical
            ),
            "lasso {}",
            c.name
        );
    }
    for c in &data.filter_ordered {
        let count = usize::try_from(c.card_count)?;
        let (mut mask, mut out) = (vec![0u8; count], vec![0i32; count]);
        let n = filter_ordered_indices(&c.selected_indices, count, &mut mask, &mut out);
        assert_eq!(&out[..n], c.expected.as_slice());
    }
    for c in &data.merge_optimistic {
        let count = usize::try_from(c.desired_count)?;
        let (mut mask, mut out) = (vec![0u8; count], vec![0i32; count]);
        let n = merge_optimistic_order(count, &c.optimistic_to_desired, &mut mask, &mut out);
        assert_eq!(&out[..n], c.expected.as_slice());
    }
    Ok(())
}

fn lasso_input_from(c: &LassoRangeCase) -> LassoRangeInput {
    LassoRangeInput {
        card_count: c.card_count,
        ref_index: c.ref_index,
        container_width: c.container_width,
        margin_left: c.margin_left,
        margin_right: c.margin_right,
        origin_x: c.origin_x,
        origin_y: c.origin_y,
        container_height: c.container_height,
        scroll_offset: c.scroll_offset,
        rect_left: c.rect_left,
        rect_top: c.rect_top,
        rect_right: c.rect_right,
        rect_bottom: c.rect_bottom,
        row_top: c.row_top,
        row_bottom: c.row_bottom,
        swept: c.swept,
    }
}

// ---------------------------------------------------------------------------
// 5. sensitive-jwt-cases.json
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SensitiveJwtGolden {
    sensitive_analyze_cases: Vec<SensitiveAnalyzeCase>,
    jwt_cases: Vec<JwtCase>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SensitiveAnalyzeCase {
    name: String,
    text: String,
    source_app: String,
    source_exe: String,
    expected_reason: i32,
    expected_confidence: i32,
    expected_mask: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct JwtCase {
    name: String,
    token: String,
    expected_reason: i32,
    expected_confidence: i32,
    expected_mask: bool,
}

#[cfg_attr(miri, ignore)]
#[test]
fn golden_sensitive_and_jwt_matches_baseline() -> TestResult {
    let data: SensitiveJwtGolden = load_golden("sensitive-jwt-cases.json")?;
    for c in &data.sensitive_analyze_cases {
        let res = analyze(&c.text, &c.source_app, &c.source_exe);
        assert_eq!(res.reason as i32, c.expected_reason, "sensitive {}", c.name);
        assert_eq!(
            res.confidence as i32, c.expected_confidence,
            "sensitive {}",
            c.name
        );
        assert_eq!(res.should_mask(), c.expected_mask, "sensitive {}", c.name);

        let t16: Vec<u16> = c.text.encode_utf16().collect();
        let a16: Vec<u16> = c.source_app.encode_utf16().collect();
        let e16: Vec<u16> = c.source_exe.encode_utf16().collect();
        assert_eq!(analyze_utf16(&t16, &a16, &e16), res, "utf16 {}", c.name);
    }
    for c in &data.jwt_cases {
        let res = analyze(&c.token, "", "");
        assert_eq!(res.reason as i32, c.expected_reason, "jwt {}", c.name);
        assert_eq!(
            res.confidence as i32, c.expected_confidence,
            "jwt {}",
            c.name
        );
        assert_eq!(res.should_mask(), c.expected_mask, "jwt {}", c.name);
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// 6. ssrf-ip-drop-cases.json
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SsrfIpDropGolden {
    #[serde(rename = "ipPublicPrivateCases")]
    ip_public_private: Vec<IpCase>,
    #[serde(rename = "blockedDevicePathCases")]
    blocked_device_path: Vec<BlockedPathCase>,
    #[serde(rename = "dropExtractionCases")]
    drop_extraction: DropExtractionCases,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct IpCase {
    ip: String,
    expected_public: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BlockedPathCase {
    path: String,
    expected_blocked: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DropExtractionCases {
    download_url: Vec<DownloadUrlCase>,
    data_uri: Vec<DataUriCase>,
    html_img_src: Vec<HtmlImgSrcCase>,
    source_url: Vec<SourceUrlCase>,
    strip_html_fragment: Vec<StripHtmlCase>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DownloadUrlCase {
    input: String,
    expected_found: bool,
    expected_url: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DataUriCase {
    uri: String,
    max_bytes: i32,
    expected_valid: bool,
    expected_comma: i32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HtmlImgSrcCase {
    html: String,
    expected_found: bool,
    expected_src: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SourceUrlCase {
    html: String,
    expected_found: bool,
    expected_url: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StripHtmlCase {
    html: String,
    expected: String,
}

#[cfg_attr(miri, ignore)]
#[test]
fn golden_ssrf_and_drop_extraction_matches_baseline() -> TestResult {
    let data: SsrfIpDropGolden = load_golden("ssrf-ip-drop-cases.json")?;
    for c in &data.ip_public_private {
        let bytes = match c.ip.parse::<IpAddr>()? {
            IpAddr::V4(v4) => v4.octets().to_vec(),
            IpAddr::V6(v6) => v6.octets().to_vec(),
        };
        assert_eq!(
            is_public_ip_bytes(&bytes)?,
            c.expected_public,
            "ip {}",
            c.ip
        );
    }
    for c in &data.blocked_device_path {
        assert_eq!(
            is_blocked_device_path(&c.path),
            c.expected_blocked,
            "path {}",
            c.path
        );
    }
    verify_drop_extraction(&data.drop_extraction);
    Ok(())
}

fn verify_drop_extraction(drop: &DropExtractionCases) {
    for c in &drop.download_url {
        let got = extract_download_url_image(&c.input);
        assert_eq!(
            (got.is_some(), got.unwrap_or_default()),
            (c.expected_found, c.expected_url.as_str())
        );
    }
    for c in &drop.data_uri {
        let got = validate_data_uri_image(&c.uri, c.max_bytes);
        assert_eq!(got.is_some(), c.expected_valid);
        assert_eq!(
            got.map_or(-1, |idx| i32::try_from(idx).unwrap_or(-1)),
            c.expected_comma
        );
    }
    for c in &drop.html_img_src {
        let got = extract_html_img_src(&c.html).map(|(off, len)| &c.html[off..off + len]);
        assert_eq!(
            (got.is_some(), got.unwrap_or_default()),
            (c.expected_found, c.expected_src.as_str())
        );
    }
    for c in &drop.source_url {
        let got = extract_source_url(&c.html).map(|(off, len)| &c.html[off..off + len]);
        assert_eq!(
            (got.is_some(), got.unwrap_or_default()),
            (c.expected_found, c.expected_url.as_str())
        );
    }
    for c in &drop.strip_html_fragment {
        assert_eq!(strip_html_fragment_tags(&c.html), c.expected);
    }
}
