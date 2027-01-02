//! Async HTTP downloads, Frankfurter v2 currency rate cache, `NuPkg` extraction, and GGUF import.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::sys::fs::Win32ReparseInspector;
use parking_lot::Mutex;
use reqwest::StatusCode;
use reqwest::header::{CONTENT_RANGE, RANGE};
use reqwest::redirect::Policy;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use vnotch_core::security::paths::{
    SafeDeleteMode, has_blocked_reparse_point, safe_delete_path, validate_delete_path,
};
use vnotch_core::translation::currency::RateWindowInput;
use vnotch_core::translation::policy::{
    CPU_AVX2_ASSETS, CPU_NOAVX_ASSETS, CT2_RUNTIME_ASSETS, ORT_DIRECTML_ASSETS,
};
use vnotch_core::translation::{
    BUILTIN_GGUF_CATALOG, MAX_RUNTIME_NUPKG_BYTES, PromptKind, VULKAN_ASSETS,
    VULKAN_NUPKG_PREFIXES, convert_amount, extract_nupkg_assets, is_allowed_model_download_uri,
    is_allowed_runtime_download_uri, is_split_gguf_file_name, is_supported_currency,
    is_valid_custom_model_id, try_parse_selected_price, validate_gguf_header, validate_rate_window,
};
use vnotch_core::{TranslationError, VnCoreError};

const RATE_HTTP_TIMEOUT: Duration = Duration::from_secs(8);
const RATE_MAX_BODY_BYTES: usize = 16 * 1024;
const RATE_MAX_VALUE: f64 = 1_000_000_000.0;
const RATE_ERROR_BACKOFF: Duration = Duration::from_secs(300);
const DOWNLOAD_CHUNK_TIMEOUT: Duration = Duration::from_secs(45);
const MAX_REDIRECT_HOPS: usize = 5;

fn url_uri_parts(url: &reqwest::Url) -> (&str, i32, bool, &str) {
    let scheme = url.scheme();
    let user_len = i32::try_from(url.username().len()).unwrap_or(1);
    let default_port = url.port().is_none();
    let host = url.host_str().unwrap_or("");
    (scheme, user_len, default_port, host)
}

fn is_allowed_frankfurter_uri(url: &reqwest::Url) -> bool {
    let (scheme, user_len, default_port, host) = url_uri_parts(url);
    scheme == "https"
        && user_len == 0
        && default_port
        && host.eq_ignore_ascii_case("api.frankfurter.dev")
}

fn redirect_target_allowed(initial: &reqwest::Url, target: &reqwest::Url) -> bool {
    if initial.as_str() == cpu_release_url("avx2") || initial.as_str() == cpu_release_url("noavx") {
        return vnotch_core::updater::is_trusted_release_redirect(target.as_str());
    }
    let (is_s, is_u, is_d, is_h) = url_uri_parts(initial);
    let (ts, tu, td, th) = url_uri_parts(target);
    if is_allowed_model_download_uri(is_s, is_u, is_d, is_h) {
        return is_allowed_model_download_uri(ts, tu, td, th);
    }
    if is_allowed_runtime_download_uri(is_s, is_u, is_d, is_h) {
        return is_allowed_runtime_download_uri(ts, tu, td, th);
    }
    if is_allowed_frankfurter_uri(initial) {
        return is_allowed_frankfurter_uri(target);
    }
    false
}

fn is_redirect_hop_allowed(
    previous_count: usize,
    initial: &reqwest::Url,
    target: &reqwest::Url,
) -> bool {
    previous_count <= MAX_REDIRECT_HOPS && redirect_target_allowed(initial, target)
}

/// Builds the hardened M11 HTTP client (`no_proxy`, bounded `<= 5` redirects checked against allowlists).
///
/// # Errors
/// Returns [`VnCoreError::Failure`] if `reqwest::Client` construction fails.
pub fn build_m11_http_client() -> Result<reqwest::Client, VnCoreError> {
    let policy = Policy::custom(|attempt| {
        if attempt.previous().len() >= MAX_REDIRECT_HOPS {
            return attempt.error("too many redirects");
        }
        let initial = attempt.previous().first().unwrap_or(attempt.url());
        if !is_redirect_hop_allowed(attempt.previous().len(), initial, attempt.url()) {
            return attempt.error("disallowed redirect target");
        }
        attempt.follow()
    });
    reqwest::Client::builder()
        .no_proxy()
        .redirect(policy)
        .build()
        .map_err(|e| VnCoreError::Failure(format!("http client build failed: {e}")))
}

/// Cached Frankfurter v2 daily currency rate entry.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CachedCurrencyRate {
    /// Base ISO currency (`"USD"`).
    pub base: String,
    /// Quote ISO currency (`"VND"`).
    pub quote: String,
    /// Rate value (`quote` per 1 `base`).
    pub rate: f64,
    /// Rate effective date day number (Unix day number).
    pub date_day: i32,
    /// Day number when this rate was checked/fetched.
    pub checked_day: i32,
}

/// Result of converting a selected price string.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CurrencyConversionResult {
    /// Original parsed decimal amount.
    pub source_amount: String,
    /// Resolved source ISO 4217 currency code.
    pub source_currency: String,
    /// Converted formatted decimal amount.
    pub target_amount: String,
    /// Target ISO 4217 currency code.
    pub target_currency: String,
    /// Exchange rate used.
    pub rate: f64,
}

/// Custom imported GGUF model profile metadata.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomModelProfile {
    /// Display title bounded to the persisted metadata limit.
    pub display_name: String,
    /// Derived model identifier (`"custom-<slug>"`).
    pub model_id: String,
    /// Prompt format family (`"general"`, `"translategemma"`, `"hunyuan"`).
    pub prompt_kind: String,
    /// Model filename inside storage.
    pub file_name: String,
    /// Lowercase hex SHA-256 digest of the GGUF file.
    pub sha256: String,
    /// Byte length of the GGUF file.
    pub size_bytes: u64,
}

#[derive(Deserialize)]
struct FrankfurterRateDto {
    base: Option<String>,
    quote: Option<String>,
    rate: Option<f64>,
    date: Option<String>,
}

fn unix_day_number_now() -> i32 {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    i32::try_from(secs / 86_400).unwrap_or(0)
}

fn parse_iso_date_day_number(date: &str) -> Option<i32> {
    let mut parts = date.split('-');
    let year: i64 = parts.next()?.parse().ok()?;
    let month: i64 = parts.next()?.parse().ok()?;
    let day: i64 = parts.next()?.parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    // Howard Hinnant civil-from-days inverse (`days_from_civil`).
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    i32::try_from(era * 146_097 + doe - 719_468).ok()
}

fn rate_cache_path(cache_dir: &Path, from: &str, to: &str) -> PathBuf {
    cache_dir.join(format!("{from}-{to}.json"))
}

fn read_cached_rate(
    cache_dir: &Path,
    from: &str,
    to: &str,
    today: i32,
) -> Option<CachedCurrencyRate> {
    let path = rate_cache_path(cache_dir, from, to);
    let meta = fs::metadata(&path).ok()?;
    if meta.len() > u64::try_from(RATE_MAX_BODY_BYTES).unwrap_or(16_384) {
        return None;
    }
    let raw = fs::read_to_string(path).ok()?;
    let cached: CachedCurrencyRate = serde_json::from_str(&raw).ok()?;
    let valid = validate_rate_window(&RateWindowInput {
        rate_base: &cached.base,
        rate_quote: &cached.quote,
        source: from,
        target: to,
        rate_in_bounds: cached.rate.is_finite()
            && cached.rate > 0.0
            && cached.rate <= RATE_MAX_VALUE,
        rate_date_day_number: cached.date_day,
        rate_checked_day_number: cached.checked_day,
        today_day_number: today,
    });
    valid.then_some(cached)
}

fn write_cached_rate(cache_dir: &Path, entry: &CachedCurrencyRate) {
    if fs::create_dir_all(cache_dir).is_err() {
        return;
    }
    let path = rate_cache_path(cache_dir, &entry.base, &entry.quote);
    let tmp = cache_dir.join(format!("{}-{}.json.tmp", entry.base, entry.quote));
    if let Ok(json) = serde_json::to_vec(entry)
        && fs::write(&tmp, json).is_ok()
        && fs::rename(&tmp, &path).is_err()
    {
        let _ = fs::remove_file(&tmp);
    }
}

async fn read_bounded_rate_body(mut resp: reqwest::Response) -> Result<Vec<u8>, VnCoreError> {
    let max_u64 = u64::try_from(RATE_MAX_BODY_BYTES).unwrap_or(16_384);
    if resp.content_length().is_some_and(|len| len > max_u64) {
        return Err(VnCoreError::LimitExceeded(
            "currency response exceeds 16 KiB",
        ));
    }
    let mut body = Vec::new();
    while let Some(chunk) = tokio::time::timeout(RATE_HTTP_TIMEOUT, resp.chunk())
        .await
        .map_err(|_| VnCoreError::Failure("currency HTTP read timeout".to_owned()))?
        .map_err(|e| VnCoreError::Failure(format!("currency HTTP read error: {e}")))?
    {
        if body.len().saturating_add(chunk.len()) > RATE_MAX_BODY_BYTES {
            return Err(VnCoreError::LimitExceeded(
                "currency response exceeds 16 KiB",
            ));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

fn parse_frankfurter_rate_body(
    body: &[u8],
    from: &str,
    to: &str,
    today: i32,
) -> Result<CachedCurrencyRate, VnCoreError> {
    let dto: FrankfurterRateDto = serde_json::from_slice(body)
        .map_err(|e| VnCoreError::Failure(format!("currency JSON error: {e}")))?;
    let rate = dto
        .rate
        .filter(|r| r.is_finite() && *r > 0.0 && *r <= RATE_MAX_VALUE)
        .ok_or_else(|| VnCoreError::Failure("missing or out-of-bounds currency rate".to_owned()))?;
    let date_day = dto
        .date
        .as_deref()
        .and_then(parse_iso_date_day_number)
        .ok_or_else(|| VnCoreError::Failure("missing or invalid currency date".to_owned()))?;
    let base = dto.base.unwrap_or_default();
    let quote = dto.quote.unwrap_or_default();
    if !validate_rate_window(&RateWindowInput {
        rate_base: &base,
        rate_quote: &quote,
        source: from,
        target: to,
        rate_in_bounds: true,
        rate_date_day_number: date_day,
        rate_checked_day_number: today,
        today_day_number: today,
    }) {
        return Err(VnCoreError::Failure(
            "currency rate failed validation window".to_owned(),
        ));
    }
    Ok(CachedCurrencyRate {
        base,
        quote,
        rate,
        date_day,
        checked_day: today,
    })
}

async fn fetch_frankfurter_rate(
    client: &reqwest::Client,
    from: &str,
    to: &str,
    today: i32,
) -> Result<CachedCurrencyRate, VnCoreError> {
    if !is_supported_currency(from) || !is_supported_currency(to) {
        return Err(VnCoreError::InvalidArg("unsupported currency code"));
    }
    let url = format!("https://api.frankfurter.dev/v2/rate/{from}/{to}");
    let resp = client
        .get(&url)
        .timeout(RATE_HTTP_TIMEOUT)
        .send()
        .await
        .map_err(|e| VnCoreError::Failure(format!("currency HTTP error: {e}")))?;
    if !resp.status().is_success() {
        return Err(VnCoreError::Failure(format!(
            "currency HTTP status {}",
            resp.status()
        )));
    }
    let body = read_bounded_rate_body(resp).await?;
    parse_frankfurter_rate_body(&body, from, to, today)
}

/// Inputs for [`convert_selected_price_with_backoff`].
pub struct PriceConvertInput<'a> {
    /// Selected price text.
    pub text: &'a str,
    /// Source language code.
    pub source_lang: &'a str,
    /// Target ISO 4217 currency code.
    pub target_currency: &'a str,
    /// Optional override source currency code.
    pub override_currency: &'a str,
}

fn check_cached_or_backoff<S: ::std::hash::BuildHasher>(
    cache_dir: &Path,
    pair: (&str, &str),
    today: i32,
    retry_after: Option<&HashMap<String, Instant, S>>,
) -> Result<Option<CachedCurrencyRate>, VnCoreError> {
    let (from, to) = pair;
    let cached = read_cached_rate(cache_dir, from, to, today);
    if let Some(ref c) = cached
        && c.checked_day == today
    {
        return Ok(Some(c.clone()));
    }
    let key = format!("{from}-{to}");
    if retry_after
        .and_then(|map| map.get(&key))
        .is_some_and(|until| *until > Instant::now())
    {
        return cached
            .map(Some)
            .ok_or_else(|| VnCoreError::Failure("translation.currencyUnavailable".to_owned()));
    }
    Ok(None)
}

async fn resolve_currency_rate<S: ::std::hash::BuildHasher>(
    client: &reqwest::Client,
    cache_dir: &Path,
    pair: (&str, &str),
    retry_after: Option<&mut HashMap<String, Instant, S>>,
) -> Result<CachedCurrencyRate, VnCoreError> {
    let (from, to) = pair;
    let today = unix_day_number_now();
    if from == to {
        return Ok(CachedCurrencyRate {
            base: from.to_owned(),
            quote: to.to_owned(),
            rate: 1.0,
            date_day: today,
            checked_day: today,
        });
    }
    if let Some(hit) = check_cached_or_backoff(cache_dir, pair, today, retry_after.as_deref())? {
        return Ok(hit);
    }
    let cached = read_cached_rate(cache_dir, from, to, today);
    match fetch_frankfurter_rate(client, from, to, today).await {
        Ok(fresh) => {
            write_cached_rate(cache_dir, &fresh);
            Ok(fresh)
        }
        Err(err) => {
            if let Some(map) = retry_after {
                map.insert(format!("{from}-{to}"), Instant::now() + RATE_ERROR_BACKOFF);
            }
            cached.ok_or(err)
        }
    }
}

/// Converts a selected price string against cached or live Frankfurter v2 exchange rates,
/// enforcing a 5-minute error backoff across retries.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] for non-price text or [`VnCoreError::Failure`] on HTTP errors.
pub async fn convert_selected_price_with_backoff<S: ::std::hash::BuildHasher>(
    client: &reqwest::Client,
    cache_dir: &Path,
    input: PriceConvertInput<'_>,
    retry_after: Option<&mut HashMap<String, Instant, S>>,
) -> Result<CurrencyConversionResult, VnCoreError> {
    if !is_supported_currency(input.target_currency) {
        return Err(VnCoreError::InvalidArg("unsupported target currency"));
    }
    let parsed =
        try_parse_selected_price(input.text, input.source_lang, "", input.override_currency)
            .ok_or(VnCoreError::InvalidArg(
                "selected text is not a valid price",
            ))?;
    if !is_supported_currency(&parsed.currency) {
        return Err(VnCoreError::InvalidArg("unsupported source currency"));
    }
    let entry = resolve_currency_rate(
        client,
        cache_dir,
        (&parsed.currency, input.target_currency),
        retry_after,
    )
    .await?;
    let rate_str = format!("{:.12}", entry.rate);
    let converted = convert_amount(&parsed.amount, &rate_str, input.target_currency)
        .ok_or_else(|| VnCoreError::Failure("currency conversion overflow".to_owned()))?;
    Ok(CurrencyConversionResult {
        source_amount: parsed.amount,
        source_currency: parsed.currency,
        target_amount: converted,
        target_currency: input.target_currency.to_owned(),
        rate: entry.rate,
    })
}

fn stream_sha256_file(file: &mut File) -> Result<(String, u64), VnCoreError> {
    let mut header = [0_u8; 24];
    let head_len = file.read(&mut header).map_err(|e| {
        VnCoreError::Translation(TranslationError::ModelInvalid(format!("read failed: {e}")))
    })?;
    if !validate_gguf_header(&header[..head_len]) {
        return Err(VnCoreError::Translation(TranslationError::ModelInvalid(
            "file does not have a valid GGUF header".to_owned(),
        )));
    }
    let mut hasher = Sha256::new();
    hasher.update(&header[..head_len]);
    let mut total = u64::try_from(head_len).unwrap_or(0);
    let mut buf = vec![0_u8; 65_536];
    loop {
        let count = file.read(&mut buf).map_err(|e| {
            VnCoreError::Translation(TranslationError::ModelInvalid(format!("read failed: {e}")))
        })?;
        if count == 0 {
            break;
        }
        hasher.update(&buf[..count]);
        total = total.saturating_add(u64::try_from(count).unwrap_or(0));
    }
    let finalized = hasher.finalize();
    let mut digest = String::with_capacity(64);
    for byte in finalized.as_slice() {
        let _ = write!(digest, "{byte:02x}");
    }
    Ok((digest, total))
}

fn hash_and_verify_gguf(
    path: &Path,
    expected_sha256: Option<&str>,
) -> Result<(String, u64), VnCoreError> {
    let mut file = File::open(path).map_err(|e| {
        VnCoreError::Translation(TranslationError::ModelInvalid(format!("open failed: {e}")))
    })?;
    let (digest, total) = stream_sha256_file(&mut file)?;
    if let Some(expected) = expected_sha256
        && !digest.eq_ignore_ascii_case(expected)
    {
        return Err(VnCoreError::Translation(TranslationError::ModelInvalid(
            "SHA-256 verification failed".to_owned(),
        )));
    }
    Ok((digest, total))
}

fn hash_file_sha256_hex(file: &mut File) -> Result<String, VnCoreError> {
    let mut hasher = Sha256::new();
    let mut buf = vec![0_u8; 65_536];
    loop {
        let count = file.read(&mut buf).map_err(|e| {
            VnCoreError::Translation(TranslationError::ModelInvalid(format!("read failed: {e}")))
        })?;
        if count == 0 {
            break;
        }
        hasher.update(&buf[..count]);
    }
    let finalized = hasher.finalize();
    let mut digest = String::with_capacity(64);
    for byte in finalized.as_slice() {
        let _ = write!(digest, "{byte:02x}");
    }
    Ok(digest)
}

fn verify_file_sha256_exact(
    path: &Path,
    expected_size: u64,
    expected_sha256: &str,
) -> Result<(), VnCoreError> {
    let mut file = File::open(path).map_err(|e| {
        VnCoreError::Translation(TranslationError::ModelInvalid(format!("open failed: {e}")))
    })?;
    let actual_len = file
        .metadata()
        .map_err(|e| {
            VnCoreError::Translation(TranslationError::ModelInvalid(format!("stat failed: {e}")))
        })?
        .len();
    if actual_len != expected_size {
        return Err(VnCoreError::Translation(TranslationError::ModelInvalid(
            "asset byte length mismatch".to_owned(),
        )));
    }
    let digest = hash_file_sha256_hex(&mut file)?;
    if !digest.eq_ignore_ascii_case(expected_sha256) {
        return Err(VnCoreError::Translation(TranslationError::ModelInvalid(
            "SHA-256 verification failed".to_owned(),
        )));
    }
    Ok(())
}

/// Validates and imports a user-provided custom GGUF file on disk.
///
/// # Errors
/// Returns `ModelInvalid` if GGUF verification fails, `InvalidArg` on non-`.gguf` or split GGUF names, or `Failure` on copy errors.
pub fn import_custom_gguf(
    source_path: &Path,
    models_root: &Path,
    prompt_kind: PromptKind,
) -> Result<CustomModelProfile, VnCoreError> {
    let orig_name = custom_gguf_name(source_path)?;
    let (sha256, size_bytes) = hash_and_verify_gguf(source_path, None)?;
    let model_id = format!("custom-{}", &sha256[..32]);
    if !is_valid_custom_model_id(&model_id) {
        return Err(VnCoreError::InvalidArg("derived custom model id invalid"));
    }
    let target_dir = models_root.join(&model_id);
    fs::create_dir_all(&target_dir)
        .map_err(|e| VnCoreError::Failure(format!("create model dir failed: {e}")))?;
    let file_name = "model.gguf".to_owned();
    let dest = target_dir.join(&file_name);
    if dest != source_path {
        fs::copy(source_path, &dest)
            .map_err(|e| VnCoreError::Failure(format!("copy GGUF failed: {e}")))?;
    }
    Ok(CustomModelProfile {
        display_name: vnotch_core::translation::custom_manifest::display_name(
            source_path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(orig_name),
        ),
        model_id,
        prompt_kind: prompt_kind_label(prompt_kind).to_owned(),
        file_name,
        sha256,
        size_bytes,
    })
}

fn custom_gguf_name(source_path: &Path) -> Result<&str, VnCoreError> {
    let is_gguf = source_path
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("gguf"));
    let orig_name = source_path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or(VnCoreError::InvalidArg("invalid GGUF file name"))?;
    if !is_gguf || is_split_gguf_file_name(orig_name) {
        return Err(VnCoreError::InvalidArg(
            "custom model must be a single .gguf file",
        ));
    }
    Ok(orig_name)
}

const fn prompt_kind_label(kind: PromptKind) -> &'static str {
    match kind {
        PromptKind::General => "general",
        PromptKind::TranslateGemma => "translategemma",
        PromptKind::Hunyuan => "hunyuan",
    }
}

struct DownloadSpec<'a> {
    url: &'a str,
    part_path: &'a Path,
    max_bytes: u64,
    allow_resume: bool,
    cancel: &'a AtomicBool,
}

fn parse_content_range_valid(
    resp: &reqwest::Response,
    expected_from: u64,
    expected_len: u64,
) -> bool {
    let Some(hdr) = resp
        .headers()
        .get(CONTENT_RANGE)
        .and_then(|v| v.to_str().ok())
    else {
        return false;
    };
    // Format: "bytes <start>-<end>/<total>"
    let Some(range_spec) = hdr.strip_prefix("bytes ") else {
        return false;
    };
    let Some((range_part, total_part)) = range_spec.split_once('/') else {
        return false;
    };
    let Some((start_s, _)) = range_part.split_once('-') else {
        return false;
    };
    let Ok(from) = start_s.trim().parse::<u64>() else {
        return false;
    };
    let Ok(total) = total_part.trim().parse::<u64>() else {
        return false;
    };
    from == expected_from && total == expected_len
}

enum ResumeMode {
    Fresh,
    AppendAt(u64),
}

fn open_part_writer(spec: &DownloadSpec<'_>, mode: &ResumeMode) -> Result<File, VnCoreError> {
    if let Some(parent) = spec.part_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let file = match mode {
        ResumeMode::AppendAt(_) => OpenOptions::new()
            .create(true)
            .append(true)
            .open(spec.part_path),
        ResumeMode::Fresh => File::create(spec.part_path),
    };
    file.map_err(|e| VnCoreError::Failure(format!("open .part failed: {e}")))
}

fn validate_stream_total(offset: u64, rem: u64, max_bytes: u64) -> Result<u64, VnCoreError> {
    if offset.saturating_add(rem) > max_bytes {
        return Err(VnCoreError::LimitExceeded("download exceeds max bytes"));
    }
    Ok(if rem > 0 {
        offset.saturating_add(rem)
    } else {
        max_bytes
    })
}

async fn stream_response_to_part(
    mut resp: reqwest::Response,
    spec: &DownloadSpec<'_>,
    mode: ResumeMode,
    mut on_progress: impl FnMut(u64, u64),
) -> Result<(), VnCoreError> {
    let mut offset = match mode {
        ResumeMode::Fresh => 0,
        ResumeMode::AppendAt(off) => off,
    };
    let total = validate_stream_total(offset, resp.content_length().unwrap_or(0), spec.max_bytes)?;
    let mut out = open_part_writer(spec, &mode)?;
    while let Some(chunk) = tokio::time::timeout(DOWNLOAD_CHUNK_TIMEOUT, resp.chunk())
        .await
        .map_err(|_| VnCoreError::Failure("translation.downloadTimeout".to_owned()))?
        .map_err(|e| VnCoreError::Failure(format!("stream read error: {e}")))?
    {
        if spec.cancel.load(Ordering::Acquire) {
            return Err(VnCoreError::Translation(TranslationError::Cancelled));
        }
        offset = offset.saturating_add(u64::try_from(chunk.len()).unwrap_or(0));
        if offset > spec.max_bytes {
            drop(out);
            let _ = fs::remove_file(spec.part_path);
            return Err(VnCoreError::LimitExceeded("download stream exceeded limit"));
        }
        out.write_all(&chunk)
            .map_err(|e| VnCoreError::Failure(format!("write .part failed: {e}")))?;
        on_progress(offset, total);
    }
    out.flush()
        .map_err(|e| VnCoreError::Failure(format!("flush .part failed: {e}")))
}

async fn send_range_get(
    client: &reqwest::Client,
    spec: &DownloadSpec<'_>,
    offset: &mut u64,
) -> Result<reqwest::Response, VnCoreError> {
    let mut attempts = 0_u8;
    loop {
        let mut req = client.get(spec.url);
        if spec.allow_resume && *offset > 0 {
            req = req.header(RANGE, format!("bytes={offset}-"));
        }
        let r = tokio::time::timeout(DOWNLOAD_CHUNK_TIMEOUT, req.send())
            .await
            .map_err(|_| VnCoreError::Failure("translation.downloadTimeout".to_owned()))?
            .map_err(|e| VnCoreError::Failure(format!("download HTTP error: {e}")))?;
        if r.status() == StatusCode::RANGE_NOT_SATISFIABLE && *offset > 0 && attempts == 0 {
            let _ = fs::remove_file(spec.part_path);
            *offset = 0;
            attempts += 1;
            continue;
        }
        return Ok(r);
    }
}

async fn download_to_part(
    client: &reqwest::Client,
    spec: &DownloadSpec<'_>,
    on_progress: impl FnMut(u64, u64),
) -> Result<(), VnCoreError> {
    let mut offset = if spec.allow_resume {
        fs::metadata(spec.part_path).map_or(0, |m| m.len())
    } else {
        0
    };
    if offset > spec.max_bytes {
        let _ = fs::remove_file(spec.part_path);
        offset = 0;
    }
    if spec.allow_resume && offset == spec.max_bytes {
        return Ok(());
    }
    let resp = send_range_get(client, spec, &mut offset).await?;
    if !resp.status().is_success() {
        return Err(VnCoreError::Failure(format!(
            "download HTTP status {}",
            resp.status()
        )));
    }
    let mode = if spec.allow_resume && resp.status() == StatusCode::PARTIAL_CONTENT {
        if !parse_content_range_valid(&resp, offset, spec.max_bytes) {
            return Err(VnCoreError::Translation(TranslationError::ModelInvalid(
                "unexpected Content-Range header".to_owned(),
            )));
        }
        ResumeMode::AppendAt(offset)
    } else {
        ResumeMode::Fresh
    };
    stream_response_to_part(resp, spec, mode, on_progress).await
}

/// Asset descriptor inside [`ModelStoreFsRequest`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelStoreAssetSpec {
    /// Local filename or absolute custom path.
    pub name: String,
    /// Relative path inside the remote `HuggingFace` repository.
    #[serde(default)]
    pub remote_path: String,
    /// Expected exact byte size.
    pub size: u64,
    /// Expected 64-hex SHA-256 digest.
    pub sha256: String,
}

/// Filesystem/download specification for `TranslationModelStore` operations.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelStoreFsRequest {
    /// Local model directory root (or direct file path for single-asset verification).
    pub root: String,
    /// `HuggingFace` repository (`"owner/repo"`).
    #[serde(default)]
    pub repository: String,
    /// Pinned git commit revision.
    #[serde(default)]
    pub revision: String,
    /// `true` for user-imported custom GGUF profiles.
    #[serde(default)]
    pub is_custom: bool,
    /// Source folder when importing pinned assets offline.
    #[serde(default)]
    pub source_folder: Option<String>,
    /// Assets belonging to this profile.
    pub assets: Vec<ModelStoreAssetSpec>,
}

struct BuiltinAssetPlan {
    url: String,
    dest: PathBuf,
    part: PathBuf,
    size_bytes: u64,
    sha256_hex: String,
}

fn build_verified_asset_plan(
    repo: &str,
    revision: &str,
    dest_dir: &Path,
    asset: &ModelStoreAssetSpec,
) -> Result<BuiltinAssetPlan, VnCoreError> {
    validate_runtime_asset_name(&asset.name)?;
    let url = format!(
        "https://huggingface.co/{repo}/resolve/{revision}/{}",
        asset.remote_path
    );
    let parsed =
        reqwest::Url::parse(&url).map_err(|_| VnCoreError::InvalidArg("invalid model URL"))?;
    let (scheme, user_len, default_port, host) = url_uri_parts(&parsed);
    if !is_allowed_model_download_uri(scheme, user_len, default_port, host) {
        return Err(VnCoreError::Unauthorized("disallowed model download URI"));
    }
    Ok(BuiltinAssetPlan {
        url,
        dest: dest_dir.join(&asset.name),
        part: dest_dir.join(format!("{}.part", asset.name)),
        size_bytes: asset.size,
        sha256_hex: asset.sha256.clone(),
    })
}

fn validate_dir_under_root(models_root: &Path, dest_dir: &Path) -> Result<(), VnCoreError> {
    validate_delete_path(dest_dir, &[], &Win32ReparseInspector)?;
    let abs_root = std::path::absolute(models_root)
        .map_err(|_| VnCoreError::InvalidArg("invalid models_root"))?;
    let abs_dest = std::path::absolute(dest_dir)
        .map_err(|_| VnCoreError::InvalidArg("invalid manifest root"))?;
    let r_str = abs_root
        .to_str()
        .ok_or(VnCoreError::InvalidArg("models_root must be UTF-8"))?
        .trim_end_matches(['\\', '/']);
    let d_str = abs_dest
        .to_str()
        .ok_or(VnCoreError::InvalidArg("manifest root must be UTF-8"))?
        .trim_end_matches(['\\', '/']);
    let has_child_sep = d_str.len() > r_str.len()
        && d_str
            .get(..r_str.len())
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(r_str))
        && matches!(d_str.as_bytes().get(r_str.len()), Some(b'\\' | b'/'));
    if !has_child_sep {
        return Err(VnCoreError::InvalidArg("manifest root escapes models_root"));
    }
    Ok(())
}

fn plan_manifest_json_assets(
    models_root: &Path,
    raw_json: &str,
) -> Result<(String, PathBuf, Vec<BuiltinAssetPlan>), VnCoreError> {
    let spec: ModelStoreFsRequest = serde_json::from_str(raw_json)
        .map_err(|_| VnCoreError::InvalidArg("invalid model manifest JSON"))?;
    if spec.is_custom || spec.assets.is_empty() {
        return Err(VnCoreError::InvalidArg("invalid manifest download assets"));
    }
    let dest_dir = PathBuf::from(&spec.root);
    validate_dir_under_root(models_root, &dest_dir)?;
    let mut plans = Vec::with_capacity(spec.assets.len());
    for asset in &spec.assets {
        validate_runtime_asset_name(&asset.name)?;
        plans.push(build_verified_asset_plan(
            &spec.repository,
            &spec.revision,
            &dest_dir,
            asset,
        )?);
    }
    Ok((spec.revision, dest_dir.join("verified.txt"), plans))
}

fn plan_builtin_assets(
    models_root: &Path,
    model_id: &str,
) -> Result<(String, PathBuf, Vec<BuiltinAssetPlan>), VnCoreError> {
    if model_id.trim_start().starts_with('{') {
        return plan_manifest_json_assets(models_root, model_id);
    }
    let profile = BUILTIN_GGUF_CATALOG
        .iter()
        .find(|p| p.id == model_id)
        .ok_or(VnCoreError::InvalidArg("unknown built-in model_id"))?;
    if profile.assets.is_empty() {
        return Err(VnCoreError::InvalidArg("model has no downloadable asset"));
    }
    let dest_dir = models_root.join(profile.id);
    let mut plans = Vec::with_capacity(profile.assets.len());
    for asset in profile.assets {
        let spec = ModelStoreAssetSpec {
            name: asset.name.to_owned(),
            remote_path: asset.repo_path.to_owned(),
            size: asset.size_bytes,
            sha256: asset.sha256_hex.to_owned(),
        };
        plans.push(build_verified_asset_plan(
            profile.repo_id,
            profile.revision,
            &dest_dir,
            &spec,
        )?);
    }
    Ok((
        profile.revision.to_owned(),
        dest_dir.join("verified.txt"),
        plans,
    ))
}

/// Request parameters for [`download_builtin_model_with_progress`].
pub struct BuiltinModelDownloadReq<'a> {
    /// Directory storing downloaded models.
    pub models_root: &'a Path,
    /// Catalog model identifier (`"translategemma-4b"`, etc.).
    pub model_id: &'a str,
    /// Shared cancellation flag.
    pub cancel: &'a AtomicBool,
}

struct BuiltinAssetCtx<'a> {
    client: &'a reqwest::Client,
    plan: &'a BuiltinAssetPlan,
    base_completed: u64,
    total_bytes: u64,
    cancel: &'a AtomicBool,
}

fn is_existing_valid_asset(plan: &BuiltinAssetPlan) -> bool {
    if !plan.dest.is_file() {
        return false;
    }
    if verify_file_sha256_exact(&plan.dest, plan.size_bytes, &plan.sha256_hex).is_ok() {
        return true;
    }
    let _ = fs::remove_file(&plan.dest);
    false
}

fn finalize_verified_part(plan: &BuiltinAssetPlan) -> Result<(), VnCoreError> {
    if let Err(err) = verify_file_sha256_exact(&plan.part, plan.size_bytes, &plan.sha256_hex) {
        let _ = fs::remove_file(&plan.part);
        return Err(err);
    }
    fs::rename(&plan.part, &plan.dest)
        .map_err(|e| VnCoreError::Failure(format!("rename model failed: {e}")))
}

async fn ensure_single_builtin_asset(
    ctx: BuiltinAssetCtx<'_>,
    mut on_progress: impl FnMut(u64, u64),
) -> Result<(), VnCoreError> {
    let plan = ctx.plan;
    let done = ctx.base_completed.saturating_add(plan.size_bytes);
    if is_existing_valid_asset(plan) {
        on_progress(done, ctx.total_bytes);
        return Ok(());
    }
    let spec = DownloadSpec {
        url: &plan.url,
        part_path: &plan.part,
        max_bytes: plan.size_bytes,
        allow_resume: true,
        cancel: ctx.cancel,
    };
    download_to_part(ctx.client, &spec, |asset_offset, _| {
        on_progress(
            ctx.base_completed.saturating_add(asset_offset),
            ctx.total_bytes,
        );
    })
    .await?;
    finalize_verified_part(plan)?;
    on_progress(done, ctx.total_bytes);
    Ok(())
}

/// Downloads and verifies all parts of a built-in catalog model while emitting byte-progress updates.
///
/// # Errors
/// Returns `InvalidArg` for unknown IDs, `Unauthorized` for untrusted URIs, or `ModelInvalid`/`Failure`.
pub async fn download_builtin_model_with_progress(
    client: &reqwest::Client,
    req: BuiltinModelDownloadReq<'_>,
    mut on_progress: impl FnMut(u64, u64),
) -> Result<PathBuf, VnCoreError> {
    let (revision, verified_marker, plans) = plan_builtin_assets(req.models_root, req.model_id)?;
    if let Some(parent) = verified_marker.parent() {
        fs::create_dir_all(parent).map_err(|e| map_fs_write_err(&e))?;
    }
    let total_bytes: u64 = plans.iter().map(|p| p.size_bytes).sum();
    if let Err(error) = fs::remove_file(&verified_marker)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        return Err(map_fs_write_err(&error));
    }

    let mut completed = 0_u64;
    for plan in &plans {
        ensure_single_builtin_asset(
            BuiltinAssetCtx {
                client,
                plan,
                base_completed: completed,
                total_bytes,
                cancel: req.cancel,
            },
            &mut on_progress,
        )
        .await?;
        completed = completed.saturating_add(plan.size_bytes);
    }
    fs::write(&verified_marker, revision).map_err(|e| map_fs_write_err(&e))?;
    Ok(plans[0].dest.clone())
}

fn resolve_store_asset_path(root: &Path, asset_name: &str) -> Result<PathBuf, VnCoreError> {
    validate_runtime_asset_name(asset_name)?;
    Ok(root.join(asset_name))
}

fn validate_model_store_request(req: &ModelStoreFsRequest) -> Result<(), VnCoreError> {
    validate_delete_path(Path::new(&req.root), &[], &Win32ReparseInspector)?;
    for asset in &req.assets {
        validate_runtime_asset_name(&asset.name)?;
    }
    Ok(())
}

/// Executes a synchronous `TranslationModelStore` filesystem operation (`0=IsInstalled, 1=VerifyAll, 2=ImportFolder, 3=Remove, 4=VerifySingle`).
///
/// # Errors
/// Returns `TranslationError::ModelInvalid` on hash/size mismatch, `Unauthorized` on read-only permission denial, or `Failure` on I/O errors.
pub fn run_model_store_fs_op(op: u32, req: &ModelStoreFsRequest) -> Result<bool, VnCoreError> {
    validate_model_store_request(req)?;
    match op {
        0 => Ok(is_model_store_installed(req)),
        1 => verify_model_store_assets(req).map(|()| true),
        2 => import_model_store_folder(req).map(|()| true),
        3 => remove_model_store_assets(req).map(|()| true),
        4 => {
            let asset = req
                .assets
                .first()
                .ok_or(VnCoreError::InvalidArg("missing single asset spec"))?;
            verify_file_sha256_exact(Path::new(&req.root), asset.size, &asset.sha256)?;
            Ok(true)
        }
        _ => Err(VnCoreError::InvalidArg("unknown model store fs op")),
    }
}

fn is_model_store_installed(req: &ModelStoreFsRequest) -> bool {
    let root = Path::new(&req.root);
    if !root.join("verified.txt").is_file() {
        return false;
    }
    req.assets.iter().all(|a| {
        resolve_store_asset_path(root, &a.name)
            .is_ok_and(|path| fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() == a.size))
    })
}

fn read_store_stamps(
    root: &Path,
    assets: &[ModelStoreAssetSpec],
) -> Result<Vec<(u64, Option<SystemTime>)>, VnCoreError> {
    assets
        .iter()
        .map(|a| {
            let path = resolve_store_asset_path(root, &a.name)?;
            Ok(fs::metadata(path).map_or((0, None), |m| (m.len(), m.modified().ok())))
        })
        .collect()
}

type VerifiedStampMap = HashMap<PathBuf, (u64, SystemTime, String)>;

static VERIFIED_ASSET_STAMPS: OnceLock<Mutex<VerifiedStampMap>> = OnceLock::new();

fn verified_stamp_cache() -> &'static Mutex<VerifiedStampMap> {
    VERIFIED_ASSET_STAMPS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn is_cached_verified_asset(
    path: &Path,
    size: u64,
    sha256: &str,
    stamp: (u64, Option<SystemTime>),
) -> bool {
    let (actual_len, Some(mtime)) = stamp else {
        return false;
    };
    actual_len == size
        && verified_stamp_cache()
            .lock()
            .get(path)
            .is_some_and(|(s, t, h)| *s == size && *t == mtime && h.eq_ignore_ascii_case(sha256))
}

fn record_verified_asset(path: PathBuf, size: u64, mtime: Option<SystemTime>, sha256: &str) {
    if let Some(t) = mtime {
        let mut cache = verified_stamp_cache().lock();
        if cache.len() >= 128 {
            cache.clear();
        }
        cache.insert(path, (size, t, sha256.to_owned()));
    }
}

fn verify_model_store_assets(req: &ModelStoreFsRequest) -> Result<(), VnCoreError> {
    let root = Path::new(&req.root);
    let before = read_store_stamps(root, &req.assets)?;
    for (asset, &stamp) in req.assets.iter().zip(&before) {
        let path = resolve_store_asset_path(root, &asset.name)?;
        if !is_cached_verified_asset(&path, asset.size, &asset.sha256, stamp)
            && let Err(err) = verify_file_sha256_exact(&path, asset.size, &asset.sha256)
        {
            verified_stamp_cache().lock().remove(&path);
            return Err(err);
        }
    }
    if before != read_store_stamps(root, &req.assets)? {
        return Err(VnCoreError::Translation(TranslationError::ModelInvalid(
            "asset modified during verification".to_owned(),
        )));
    }
    for (asset, &stamp) in req.assets.iter().zip(&before) {
        let path = resolve_store_asset_path(root, &asset.name)?;
        record_verified_asset(path, asset.size, stamp.1, &asset.sha256);
    }
    Ok(())
}

struct StagedImportCleanup {
    paths: Vec<PathBuf>,
}

impl Drop for StagedImportCleanup {
    fn drop(&mut self) {
        for p in &self.paths {
            let _ = fs::remove_file(p);
        }
    }
}

fn map_fs_write_err(err: &std::io::Error) -> VnCoreError {
    if err.kind() == std::io::ErrorKind::PermissionDenied {
        VnCoreError::Unauthorized("permission denied writing model asset")
    } else {
        VnCoreError::Failure(err.to_string())
    }
}

fn stage_import_assets(
    root: &Path,
    folder: &Path,
    assets: &[ModelStoreAssetSpec],
    cleanup: &mut StagedImportCleanup,
) -> Result<Vec<(PathBuf, PathBuf)>, VnCoreError> {
    let mut staged = Vec::new();
    for asset in assets {
        validate_runtime_asset_name(&asset.name)?;
        let src = folder.join(&asset.name);
        let dst = resolve_store_asset_path(root, &asset.name)?;
        if src
            .to_string_lossy()
            .eq_ignore_ascii_case(&dst.to_string_lossy())
        {
            verify_file_sha256_exact(&src, asset.size, &asset.sha256)?;
            continue;
        }
        let meta = fs::metadata(&src).map_err(|_| {
            VnCoreError::Translation(TranslationError::ModelInvalid("missing source".to_owned()))
        })?;
        if !meta.is_file() || meta.len() != asset.size {
            return Err(VnCoreError::Translation(TranslationError::ModelInvalid(
                "source asset size mismatch".to_owned(),
            )));
        }
        let tmp = PathBuf::from(format!("{}.install.part", dst.to_string_lossy()));
        cleanup.paths.push(tmp.clone());
        fs::copy(&src, &tmp).map_err(|e| map_fs_write_err(&e))?;
        verify_file_sha256_exact(&tmp, asset.size, &asset.sha256)?;
        staged.push((tmp, dst));
    }
    Ok(staged)
}

fn import_model_store_folder(req: &ModelStoreFsRequest) -> Result<(), VnCoreError> {
    let folder = Path::new(
        req.source_folder
            .as_deref()
            .ok_or(VnCoreError::InvalidArg("missing source_folder"))?,
    );
    if is_model_store_installed(req) && verify_model_store_assets(req).is_ok() {
        for asset in &req.assets {
            validate_runtime_asset_name(&asset.name)?;
            verify_file_sha256_exact(&folder.join(&asset.name), asset.size, &asset.sha256)?;
        }
        return Ok(());
    }
    let root = Path::new(&req.root);
    fs::create_dir_all(root).map_err(|e| map_fs_write_err(&e))?;
    let marker = root.join("verified.txt");
    let staged_marker = root.join("verified.txt.install.part");
    let mut cleanup = StagedImportCleanup {
        paths: vec![staged_marker.clone()],
    };
    let staged = stage_import_assets(root, folder, &req.assets, &mut cleanup)?;
    fs::write(&staged_marker, &req.revision).map_err(|e| map_fs_write_err(&e))?;
    let _ = fs::remove_file(&marker);
    for (tmp, dst) in &staged {
        fs::rename(tmp, dst).map_err(|e| map_fs_write_err(&e))?;
    }
    fs::rename(&staged_marker, &marker).map_err(|e| map_fs_write_err(&e))
}

fn remove_single_asset_files(root: &Path, asset_name: &str) -> Result<(), VnCoreError> {
    validate_runtime_asset_name(asset_name)?;
    let target = root.join(asset_name);
    verified_stamp_cache().lock().remove(&target);
    for candidate in [
        target,
        root.join(format!("{asset_name}.part")),
        root.join(format!("{asset_name}.install.part")),
    ] {
        safe_delete_path(
            &candidate,
            SafeDeleteMode::File,
            &[],
            &Win32ReparseInspector,
        )?;
    }
    Ok(())
}

fn remove_model_store_assets(req: &ModelStoreFsRequest) -> Result<(), VnCoreError> {
    let root = Path::new(&req.root);
    if root.is_dir() {
        // Delete model payloads before verified.txt so a locked asset never leaves
        // unreferenced gigabytes behind while marking the model as uninstalled.
        for asset in &req.assets {
            remove_single_asset_files(root, &asset.name)?;
        }
        safe_delete_path(
            &root.join("verified.txt"),
            SafeDeleteMode::File,
            &[],
            &Win32ReparseInspector,
        )?;
    }
    if req.is_custom && root.is_dir() {
        safe_delete_path(
            &root.join("custom.json"),
            SafeDeleteMode::File,
            &[],
            &Win32ReparseInspector,
        )?;
        safe_delete_path(root, SafeDeleteMode::Directory, &[], &Win32ReparseInspector)?;
    }
    Ok(())
}

fn validate_runtime_asset_name(name: &str) -> Result<(), VnCoreError> {
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\', ':', '\0']) {
        return Err(VnCoreError::InvalidArg("invalid runtime asset filename"));
    }
    Ok(())
}

fn csprng_hex_8() -> Result<String, VnCoreError> {
    use windows_sys::Win32::Security::Cryptography::{
        BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom,
    };
    let mut bytes = [0_u8; 8];
    // SAFETY: Passing `NULL` algorithm handle with `BCRYPT_USE_SYSTEM_PREFERRED_RNG` and an 8-byte stack buffer.
    let status = unsafe {
        BCryptGenRandom(
            std::ptr::null_mut(),
            bytes.as_mut_ptr(),
            u32::try_from(bytes.len()).unwrap_or(8),
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status != 0 {
        return Err(VnCoreError::Failure("BCryptGenRandom failed".to_owned()));
    }
    let mut hex = String::with_capacity(16);
    for b in bytes {
        let _ = write!(hex, "{b:02x}");
    }
    Ok(hex)
}

fn open_checked_atomic_tmp(
    runtime_dir: &Path,
    dst: &Path,
    name: &str,
) -> Result<(PathBuf, File), VnCoreError> {
    if has_blocked_reparse_point(runtime_dir, &Win32ReparseInspector)? {
        return Err(VnCoreError::Unauthorized(
            "runtime directory contains a reparse point",
        ));
    }
    if has_blocked_reparse_point(dst, &Win32ReparseInspector)? {
        return Err(VnCoreError::Unauthorized(
            "runtime asset target contains a reparse point",
        ));
    }
    let pid = std::process::id();
    let rand_hex = csprng_hex_8()?;
    let tmp = runtime_dir.join(format!("{name}.{pid}.{rand_hex}.tmp"));
    let out = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .map_err(|e| VnCoreError::Failure(format!("create runtime tmp asset failed: {e}")))?;
    Ok((tmp, out))
}

fn write_asset_atomic(runtime_dir: &Path, name: &str, bytes: &[u8]) -> Result<(), VnCoreError> {
    use std::io::Write;
    validate_runtime_asset_name(name)?;
    let dst = runtime_dir.join(name);
    let (tmp, mut out) = open_checked_atomic_tmp(runtime_dir, &dst, name)?;
    if let Err(e) = out.write_all(bytes).and_then(|()| out.sync_all()) {
        drop(out);
        let _ = fs::remove_file(&tmp);
        return Err(VnCoreError::Failure(format!(
            "write runtime asset failed: {e}"
        )));
    }
    drop(out);
    if let Err(e) = fs::rename(&tmp, &dst) {
        let _ = fs::remove_file(&tmp);
        return Err(VnCoreError::Failure(format!(
            "rename runtime asset failed: {e}"
        )));
    }
    Ok(())
}

const CT2_WHEEL_URL: &str = "https://files.pythonhosted.org/packages/c8/c3/99c3155ac369fde882f53333558ff89aabcee910140318c2338bd1256d5b/ctranslate2-4.9.0-cp311-cp311-win_amd64.whl";
const CT2_WHEEL_SHA256: &str = "a81306ee947ff9e8fdffd016c9131801c56472a89c50161a00dc802bd55d47b9";

#[doc(hidden)]
pub fn ensure_lite_runtime(
    allow_download: bool,
    active: impl Fn() -> bool,
) -> Result<(), VnCoreError> {
    let dir = crate::ml::current_module_dir()
        .ok_or_else(|| crate::ml::runtime_missing("module folder unknown"))?
        .join("translation");
    ensure_ct2_assets(&dir, allow_download, active)
}

fn ensure_ct2_assets(
    dir: &Path,
    allow_download: bool,
    active: impl Fn() -> bool,
) -> Result<(), VnCoreError> {
    let valid = |name: &str, digest: &str| {
        crate::ml::open_locked_non_reparse_dll(&dir.join(name))
            .and_then(|mut file| crate::ml::verify_locked_dll_sha256(&mut file, digest))
            .is_ok()
    };
    if CT2_RUNTIME_ASSETS
        .iter()
        .all(|asset| valid(asset.name, asset.sha256_hex))
    {
        return Ok(());
    }
    if !allow_download {
        return Err(VnCoreError::Unauthorized("translation.downloadBlocked"));
    }
    if !active() {
        return Err(VnCoreError::Translation(TranslationError::Cancelled));
    }
    let (part, file) = open_checked_atomic_tmp(dir, &dir.join("ctranslate2.dll"), "ct2")?;
    drop(file);
    let _cleanup = StagedImportCleanup {
        paths: vec![part.clone()],
    };
    download_ct2_wheel(&part, &active)?;
    install_ct2_assets(dir, &part, active, valid)
}

const CT2_MAX_BYTES: u64 = 64 * 1024 * 1024;

fn download_ct2_wheel(part: &Path, active: impl Fn() -> bool) -> Result<(), VnCoreError> {
    let client = build_m11_http_client()?;
    let spec = DownloadSpec {
        url: CT2_WHEEL_URL,
        part_path: part,
        max_bytes: CT2_MAX_BYTES,
        allow_resume: false,
        cancel: &AtomicBool::new(false),
    };
    crate::sys::runtime::shared_tokio_runtime()?.block_on(async {
        let task = download_to_part(&client, &spec, |_, _| {});
        tokio::pin!(task);
        loop {
            if !active() {
                return Err(VnCoreError::Translation(TranslationError::Cancelled));
            }
            tokio::select! {
                result = &mut task => return result,
                () = tokio::time::sleep(Duration::from_millis(100)) => {}
            }
        }
    })
}

const ONNX_URL: &str = "https://api.nuget.org/v3-flatcontainer/microsoft.ml.onnxruntime.directml/1.24.4/microsoft.ml.onnxruntime.directml.1.24.4.nupkg";
const ONNX_ARCHIVE_SHA256: &str =
    "57E9F11B73437BEF7A309496135D4C1F96B1A8E9DDBA60013FA27BFC1D788681";
const ONNX_ARCHIVE_SIZE: usize = 12_458_649;

fn await_archive<T>(
    active: impl Fn() -> bool,
    task: impl std::future::Future<Output = Result<T, VnCoreError>>,
) -> Result<T, VnCoreError> {
    crate::sys::runtime::shared_tokio_runtime()?.block_on(async {
        tokio::pin!(task);
        loop {
            if !active() {
                return Err(VnCoreError::Translation(TranslationError::Cancelled));
            }
            tokio::select! {
                result = &mut task => return result,
                () = tokio::time::sleep(Duration::from_millis(100)) => {}
            }
        }
    })
}

async fn fetch_runtime_archive(
    url: &str,
    limit: usize,
    mut progress: impl FnMut(u64, u64),
) -> Result<Vec<u8>, VnCoreError> {
    let client = build_m11_http_client()?;
    let mut response = tokio::time::timeout(DOWNLOAD_CHUNK_TIMEOUT, client.get(url).send())
        .await
        .map_err(|_| VnCoreError::Failure("Runtime connection timed out".into()))?
        .and_then(reqwest::Response::error_for_status)
        .map_err(|e| {
            VnCoreError::Failure(format!("Runtime download failed: {}", e.without_url()))
        })?;
    let total = response.content_length().unwrap_or(limit as u64);
    let mut bytes = Vec::with_capacity(limit);
    while let Some(chunk) = tokio::time::timeout(DOWNLOAD_CHUNK_TIMEOUT, response.chunk())
        .await
        .map_err(|_| VnCoreError::Failure("Runtime download timed out".into()))?
        .map_err(|e| VnCoreError::Failure(format!("Runtime read failed: {}", e.without_url())))?
    {
        if chunk.len() > limit - bytes.len() {
            return Err(VnCoreError::LimitExceeded(
                "Runtime package exceeds expected size",
            ));
        }
        bytes.extend_from_slice(&chunk);
        progress(bytes.len() as u64, total);
    }
    Ok(bytes)
}

fn cpu_release_url(variant: &str) -> String {
    format!(
        "https://github.com/w0otdev/V-Notch/releases/download/v{}/V-Notch-Runtime-{variant}.zip",
        env!("CARGO_PKG_VERSION")
    )
}

const CPU_NUGET_URL: &str = "https://api.nuget.org/v3-flatcontainer/llamasharp.backend.cpu/0.27.0/llamasharp.backend.cpu.0.27.0.nupkg";

async fn fetch_cpu_archive(
    variant: &str,
    active: &impl Fn() -> bool,
    mut progress: impl FnMut(u64, u64),
) -> Result<(Vec<u8>, String), VnCoreError> {
    let url = cpu_release_url(variant);
    match fetch_runtime_archive(&url, 2 * 1024 * 1024, &mut progress).await {
        Ok(bytes) => Ok((bytes, String::new())),
        Err(release_error) => {
            if !active() {
                return Err(VnCoreError::Translation(TranslationError::Cancelled));
            }
            let bytes = fetch_runtime_archive(CPU_NUGET_URL, 36_337_071, progress)
                .await
                .map_err(|e| {
                    VnCoreError::Failure(format!("GGUF release: {release_error}, NuGet: {e}"))
                })?;
            Ok((
                bytes,
                format!("LLamaSharpRuntimes/win-x64/native/{variant}/"),
            ))
        }
    }
}

/// Ensures the GGUF CPU backend is available before loading a model.
///
/// # Errors
/// Returns an error on blocked downloads, cancellation, invalid assets or installation failure.
pub fn ensure_cpu_runtime(
    runtime_dir: &Path,
    allowed: bool,
    active: impl Fn() -> bool,
    progress: impl FnMut(u64, u64),
) -> Result<(), VnCoreError> {
    let avx2 = std::is_x86_feature_detected!("avx2");
    crate::ml::validate_allowed_runtime_dir(runtime_dir, true)?;
    if crate::ml::llama_qwen::cpu_runtime_available(runtime_dir, avx2) {
        return Ok(());
    }
    if !allowed {
        return Err(VnCoreError::Unauthorized("translation.downloadBlocked"));
    }
    if !active() {
        return Err(VnCoreError::Translation(TranslationError::Cancelled));
    }
    let (variant, specs) = if avx2 {
        ("avx2", &CPU_AVX2_ASSETS)
    } else {
        ("noavx", &CPU_NOAVX_ASSETS)
    };
    let dir = runtime_dir.join(variant);
    crate::ml::validate_non_reparse_local_path(&dir)?;
    let (archive, prefix) = await_archive(&active, fetch_cpu_archive(variant, &active, progress))?;
    let assets = extract_nupkg_assets(
        std::io::Cursor::new(archive),
        &[&prefix],
        specs,
        4 * 1024 * 1024,
    )?;
    fs::create_dir_all(&dir)
        .map_err(|e| VnCoreError::Failure(format!("Create GGUF runtime directory: {e}")))?;
    for spec in specs {
        if !active() {
            return Err(VnCoreError::Translation(TranslationError::Cancelled));
        }
        let bytes = assets
            .get(spec.name)
            .ok_or(VnCoreError::InvalidArg("missing GGUF DLL"))?;
        if crate::ml::open_locked_non_reparse_dll(&dir.join(spec.name))
            .and_then(|mut file| crate::ml::verify_locked_dll_sha256(&mut file, spec.sha256_hex))
            .is_err()
        {
            write_asset_atomic(&dir, spec.name, bytes)?;
        }
    }
    Ok(())
}

fn publish_onnx(dir: &Path, bytes: &[u8], active: impl Fn() -> bool) -> Result<(), VnCoreError> {
    let name = ORT_DIRECTML_ASSETS[0].name;
    let dst = dir.join(name);
    let (tmp, file) = open_checked_atomic_tmp(dir, &dst, name)?;
    let _cleanup = StagedImportCleanup {
        paths: vec![tmp.clone()],
    };
    let mut output = file;
    output
        .write_all(bytes)
        .and_then(|()| output.sync_all())
        .map_err(|e| VnCoreError::Failure(format!("ONNX write failed: {e}")))?;
    drop(output);
    if !active() {
        return Err(VnCoreError::Translation(TranslationError::Cancelled));
    }
    if dst
        .try_exists()
        .map_err(|e| VnCoreError::Failure(format!("ONNX path check failed: {e}")))?
    {
        return Ok(());
    }
    crate::ml::ort_api::check_staged_onnx(&tmp)?;
    if !active() {
        return Err(VnCoreError::Translation(TranslationError::Cancelled));
    }
    match fs::hard_link(&tmp, dst) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(VnCoreError::Failure(format!("ONNX install failed: {e}"))),
    }
}

#[doc(hidden)]
#[must_use]
pub fn has_onnx_runtime() -> bool {
    crate::ml::current_module_dir().is_some_and(|dir| {
        let name = ORT_DIRECTML_ASSETS[0].name;
        dir.join(name).is_file() || dir.join("runtimes/win-x64/native").join(name).is_file()
    })
}

#[doc(hidden)]
pub fn download_onnx(
    allowed: bool,
    active: impl Fn() -> bool,
    progress: impl FnMut(u64, u64),
) -> Result<(), VnCoreError> {
    if !allowed {
        return Err(VnCoreError::Unauthorized(
            "settings.enableSmartCrop.blocked",
        ));
    }
    if !active() {
        return Err(VnCoreError::Translation(TranslationError::Cancelled));
    }
    let dir = crate::ml::current_module_dir()
        .ok_or_else(|| crate::ml::runtime_missing("module folder unknown"))?;
    let asset = &ORT_DIRECTML_ASSETS[0];
    let archive = await_archive(
        &active,
        fetch_runtime_archive(ONNX_URL, ONNX_ARCHIVE_SIZE, progress),
    )?;
    vnotch_core::translation::policy::verify_sha256_hex(&archive, ONNX_ARCHIVE_SHA256)?;
    let assets = extract_nupkg_assets(
        std::io::Cursor::new(archive),
        &["runtimes/win-x64/native/"],
        std::slice::from_ref(asset),
        17_328_152,
    )?;
    let bytes = assets
        .get(asset.name)
        .ok_or(VnCoreError::InvalidArg("missing ONNX DLL"))?;
    if !active() {
        return Err(VnCoreError::Translation(TranslationError::Cancelled));
    }
    if !has_onnx_runtime() {
        publish_onnx(&dir, bytes, active)?;
    }
    crate::ml::ort_api::OrtRuntimeArc::acquire(Some(&dir)).map(drop)
}

fn install_ct2_assets(
    dir: &Path,
    part: &Path,
    active: impl Fn() -> bool,
    valid: impl Fn(&str, &str) -> bool,
) -> Result<(), VnCoreError> {
    let mut wheel = crate::ml::open_locked_non_reparse_dll(part)?;
    crate::ml::verify_locked_dll_sha256(&mut wheel, CT2_WHEEL_SHA256)?;
    wheel
        .rewind()
        .map_err(|e| VnCoreError::Failure(format!("rewind CT2 archive failed: {e}")))?;
    let assets =
        extract_nupkg_assets(wheel, &["ctranslate2/"], &CT2_RUNTIME_ASSETS, CT2_MAX_BYTES)?;
    for asset in CT2_RUNTIME_ASSETS {
        if !active() {
            return Err(VnCoreError::Translation(TranslationError::Cancelled));
        }
        if !valid(asset.name, asset.sha256_hex) {
            let bytes = assets
                .get(asset.name)
                .ok_or(VnCoreError::InvalidArg("missing CT2 asset"))?;
            write_asset_atomic(dir, asset.name, bytes)?;
        }
    }
    Ok(())
}

fn write_extracted_runtime(part: &Path, runtime_dir: &Path) -> Result<Vec<String>, VnCoreError> {
    let file = File::open(part)
        .map_err(|e| VnCoreError::Failure(format!("open downloaded nupkg failed: {e}")))?;
    let map = extract_nupkg_assets(
        file,
        &VULKAN_NUPKG_PREFIXES,
        &VULKAN_ASSETS,
        MAX_RUNTIME_NUPKG_BYTES,
    )?;
    fs::create_dir_all(runtime_dir)
        .map_err(|e| VnCoreError::Failure(format!("create runtime dir failed: {e}")))?;
    let mut names = Vec::with_capacity(map.len());
    for (name, bytes) in map {
        write_asset_atomic(runtime_dir, &name, &bytes)?;
        names.push(name);
    }
    Ok(names)
}

/// Downloads and extracts the Vulkan runtime `NuPkg` (`VULKAN_NUPKG_URL`) into `runtime_dir`.
///
/// # Errors
/// Returns `Unauthorized` for disallowed URLs or `LimitExceeded`/`Failure` on invalid archives.
pub async fn download_and_extract_runtime_async(
    client: &reqwest::Client,
    url: &str,
    runtime_dir: &Path,
    cancel: &AtomicBool,
) -> Result<Vec<String>, VnCoreError> {
    let parsed =
        reqwest::Url::parse(url).map_err(|_| VnCoreError::InvalidArg("invalid runtime URI"))?;
    let (scheme, user_len, default_port, host) = url_uri_parts(&parsed);
    if !is_allowed_runtime_download_uri(scheme, user_len, default_port, host) {
        return Err(VnCoreError::Unauthorized("disallowed runtime URI"));
    }
    let part = runtime_dir.join("runtime.nupkg.part");
    download_to_part(
        client,
        &DownloadSpec {
            url,
            part_path: &part,
            max_bytes: MAX_RUNTIME_NUPKG_BYTES,
            allow_resume: false,
            cancel,
        },
        |_, _| {},
    )
    .await?;
    let res = write_extracted_runtime(&part, runtime_dir);
    let _ = fs::remove_file(&part);
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_runtime_targets_the_matching_release_and_limits_redirects() {
        let url = reqwest::Url::parse(&cpu_release_url("avx2")).unwrap();
        assert!(url.path().ends_with("/V-Notch-Runtime-avx2.zip"));
        let cdn = reqwest::Url::parse("https://release-assets.githubusercontent.com/file").unwrap();
        assert!(redirect_target_allowed(&url, &cdn));
        let other = reqwest::Url::parse("https://example.org/file").unwrap();
        assert!(!redirect_target_allowed(&url, &other));
    }

    #[test]
    fn missing_cpu_runtime_respects_local_only_and_cancellation() {
        let dir = crate::ml::current_module_dir()
            .unwrap()
            .join(format!("vn-gguf-{}", std::process::id()));
        if crate::ml::llama_qwen::cpu_runtime_available(&dir, std::is_x86_feature_detected!("avx2"))
        {
            return;
        }
        assert!(matches!(
            ensure_cpu_runtime(&dir, false, || true, |_, _| unreachable!()),
            Err(VnCoreError::Unauthorized(_))
        ));
        assert!(matches!(
            ensure_cpu_runtime(&dir, true, || false, |_, _| unreachable!()),
            Err(VnCoreError::Translation(TranslationError::Cancelled))
        ));
        assert!(!dir.exists());
    }

    #[test]
    fn smart_crop_install_preserves_an_existing_dll() -> Result<(), Box<dyn std::error::Error>> {
        let dir = std::env::temp_dir().join(format!("vnotch-onnx-{}", csprng_hex_8()?));
        fs::create_dir(&dir)?;
        let path = dir.join("onnxruntime.dll");
        fs::write(&path, b"existing")?;
        publish_onnx(&dir, b"replacement", || true)?;
        assert_eq!(fs::read(&path)?, b"existing");
        fs::remove_file(&path)?;
        assert!(publish_onnx(&dir, b"cancelled", || false).is_err());
        assert!(!path.exists());
        fs::remove_dir(&dir)?;
        Ok(())
    }

    #[test]
    fn smart_crop_download_requires_network_permission_and_an_active_request() {
        for (allowed, active) in [(false, true), (true, false)] {
            let result = download_onnx(allowed, || active, |_, _| unreachable!());
            if allowed {
                assert!(matches!(
                    result,
                    Err(VnCoreError::Translation(TranslationError::Cancelled))
                ));
            } else {
                assert!(matches!(result, Err(VnCoreError::Unauthorized(_))));
            }
        }
    }

    #[test]
    fn missing_lite_runtime_respects_offline_mode_and_cancellation() {
        let dir = std::env::temp_dir().join(format!("vnotch-ct2-{}", std::process::id()));
        assert!(matches!(
            ensure_ct2_assets(&dir, false, || true),
            Err(VnCoreError::Unauthorized("translation.downloadBlocked"))
        ));
        assert!(matches!(
            ensure_ct2_assets(&dir, true, || false),
            Err(VnCoreError::Translation(TranslationError::Cancelled))
        ));
        assert!(!dir.exists());
    }

    #[test]
    fn parse_iso_date_matches_unix_days() {
        assert_eq!(parse_iso_date_day_number("1970-01-01"), Some(0));
        assert_eq!(parse_iso_date_day_number("1970-01-02"), Some(1));
        assert_eq!(parse_iso_date_day_number("2026-01-01"), Some(20_454));
        assert_eq!(parse_iso_date_day_number("bad"), None);
    }

    #[test]
    fn redirect_policy_enforces_allowlist_and_frankfurter() {
        let hf = reqwest::Url::parse("https://huggingface.co/a/b").ok();
        let hf_cdn = reqwest::Url::parse("https://cas-bridge.xethub.hf.co/obj").ok();
        let evil = reqwest::Url::parse("https://evil.example.com/payload").ok();
        let fk = reqwest::Url::parse("https://api.frankfurter.dev/v2/rate/USD/VND").ok();
        if let (Some(hf), Some(hf_cdn), Some(evil), Some(fk)) = (hf, hf_cdn, evil, fk) {
            assert!(redirect_target_allowed(&hf, &hf_cdn));
            assert!(!redirect_target_allowed(&hf, &evil));
            assert!(!redirect_target_allowed(&fk, &hf_cdn));
            assert!(redirect_target_allowed(&fk, &fk));
            assert!(is_redirect_hop_allowed(5, &hf, &hf_cdn));
            assert!(!is_redirect_hop_allowed(6, &hf, &hf_cdn));
        }
    }

    #[test]
    fn convert_selected_price_rejects_invalid_target_currency() {
        let rt = tokio::runtime::Builder::new_current_thread().build();
        let client = build_m11_http_client();
        assert!(rt.is_ok() && client.is_ok());
        if let (Ok(rt), Ok(client)) = (rt, client) {
            let dir = std::env::temp_dir().join("vnotch-m11-cur-validate");
            let res = rt.block_on(convert_selected_price_with_backoff::<
                std::collections::hash_map::RandomState,
            >(
                &client,
                &dir,
                PriceConvertInput {
                    text: "$10.00",
                    source_lang: "en",
                    target_currency: "../../evil",
                    override_currency: "",
                },
                None,
            ));
            assert!(matches!(
                res,
                Err(VnCoreError::InvalidArg("unsupported target currency"))
            ));
        }
    }

    #[test]
    fn rate_cache_uses_hyphen_and_caps_oversize_files() {
        let dir = std::env::temp_dir().join("vnotch-m11-rate-test");
        let _ = fs::remove_dir_all(&dir);
        let today = 20_500;
        let entry = CachedCurrencyRate {
            base: "USD".to_owned(),
            quote: "VND".to_owned(),
            rate: 25_000.0,
            date_day: today,
            checked_day: today,
        };
        write_cached_rate(&dir, &entry);
        assert!(dir.join("USD-VND.json").is_file());
        assert!(read_cached_rate(&dir, "USD", "VND", today).is_some());

        // Oversized (> 16 KiB) disk cache file must be rejected cleanly.
        let big = vec![b' '; RATE_MAX_BODY_BYTES + 16];
        let _ = fs::write(dir.join("EUR-USD.json"), big);
        assert!(read_cached_rate(&dir, "EUR", "USD", today).is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn plan_builtin_assets_covers_all_parts_and_gemma31b_size() {
        let root = Path::new(r"C:\models");
        let qwen_res = plan_builtin_assets(root, "qwen25-14b");
        assert!(qwen_res.is_ok());
        if let Ok((_, _, qwen_parts)) = qwen_res {
            assert_eq!(qwen_parts.len(), 3);
        }
        let g31_res = plan_builtin_assets(root, "gemma4-31b");
        assert!(g31_res.is_ok());
        if let Ok((_, _, g31)) = g31_res {
            assert_eq!(g31.len(), 1);
            assert!(g31[0].size_bytes > 16 * 1024 * 1024 * 1024);
        }
    }

    #[test]
    fn import_custom_gguf_generates_32_hex_id() {
        let root = std::env::temp_dir().join("vnotch-m11-custom-id-test");
        let _ = fs::remove_dir_all(&root);
        let _ = fs::create_dir_all(&root);
        let src = root.join("My Cool Model.gguf");
        let mut gguf = vec![0_u8; 32];
        gguf[..4].copy_from_slice(b"GGUF");
        gguf[4..8].copy_from_slice(&3_u32.to_le_bytes());
        gguf[8..16].copy_from_slice(&1_u64.to_le_bytes());
        let _ = fs::write(&src, &gguf);
        let prof = import_custom_gguf(&src, &root, PromptKind::General);
        assert!(
            prof.as_ref()
                .is_ok_and(|p| is_valid_custom_model_id(&p.model_id))
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn runtime_dl_rejects_traversal_asset_names() {
        let dir = std::env::temp_dir().join(format!("vnotch-dl-guard-{}", std::process::id()));
        for bad in [
            "",
            ".",
            "..",
            "../evil",
            r"a\b",
            "C:\\evil.gguf",
            "a:b",
            "a\0b",
        ] {
            assert!(resolve_store_asset_path(&dir, bad).is_err());
            let spec = ModelStoreAssetSpec {
                name: bad.to_owned(),
                remote_path: "m.gguf".to_owned(),
                size: 4,
                sha256: "0".repeat(64),
            };
            assert!(build_verified_asset_plan("o/r", "rev", &dir, &spec).is_err());
        }
    }

    #[test]
    fn runtime_dl_rejects_manifest_root_escape() {
        let root = std::env::temp_dir().join(format!("vnotch-dl-esc-{}", std::process::id()));
        let escape = root.join("..").join("outside");
        let raw = serde_json::json!({
            "root": escape.to_string_lossy(),
            "repository": "o/r",
            "revision": "rev",
            "isCustom": false,
            "assets": [{ "name": "m.gguf", "remotePath": "m.gguf", "size": 4, "sha256": "0".repeat(64) }]
        })
        .to_string();
        assert!(plan_manifest_json_assets(&root, &raw).is_err());
    }

    #[test]
    fn remove_model_store_assets_keeps_verified_marker_when_asset_is_locked() {
        use std::os::windows::fs::OpenOptionsExt;

        let dir = std::env::temp_dir().join(format!("vnotch-dl-lock-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let asset_path = dir.join("model.gguf");
        let marker_path = dir.join("verified.txt");
        fs::write(&asset_path, b"weights").unwrap();
        fs::write(&marker_path, b"rev1").unwrap();
        let req = ModelStoreFsRequest {
            root: dir.to_string_lossy().into_owned(),
            repository: String::new(),
            revision: "rev1".to_owned(),
            is_custom: false,
            source_folder: None,
            assets: vec![ModelStoreAssetSpec {
                name: "model.gguf".to_owned(),
                remote_path: String::new(),
                size: 7,
                sha256: "0".repeat(64),
            }],
        };
        // Hold the file open without FILE_SHARE_DELETE to simulate an active mmap/load lock.
        let lock = OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&asset_path)
            .unwrap();
        assert!(remove_model_store_assets(&req).is_err());
        assert!(asset_path.exists());
        assert!(marker_path.exists());
        drop(lock);
        assert!(remove_model_store_assets(&req).is_ok());
        assert!(!asset_path.exists());
        assert!(!marker_path.exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
