//! Async HTTP downloads, Frankfurter v2 currency rate cache, `NuPkg` extraction, and GGUF import.

use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use vnotch_core::translation::currency::RateWindowInput;
use vnotch_core::translation::{
    BUILTIN_GGUF_CATALOG, MAX_RUNTIME_NUPKG_BYTES, PromptKind, VULKAN_ASSETS,
    VULKAN_NUPKG_PREFIXES, convert_amount, extract_nupkg_assets, is_allowed_model_download_uri,
    is_allowed_runtime_download_uri, is_valid_custom_model_id, try_parse_selected_price,
    validate_gguf_header, validate_rate_window,
};
use vnotch_core::{TranslationError, VnCoreError};

const RATE_HTTP_TIMEOUT: Duration = Duration::from_secs(10);
const DOWNLOAD_HTTP_TIMEOUT: Duration = Duration::from_secs(300);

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

fn read_cached_rate(
    cache_dir: &Path,
    from: &str,
    to: &str,
    today: i32,
) -> Option<CachedCurrencyRate> {
    let path = cache_dir.join(format!("{from}_{to}.json"));
    let raw = fs::read_to_string(path).ok()?;
    let cached: CachedCurrencyRate = serde_json::from_str(&raw).ok()?;
    let valid = validate_rate_window(&RateWindowInput {
        rate_base: &cached.base,
        rate_quote: &cached.quote,
        source: from,
        target: to,
        rate_in_bounds: cached.rate.is_finite() && cached.rate > 0.0,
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
    let path = cache_dir.join(format!("{}_{}.json", entry.base, entry.quote));
    if let Ok(json) = serde_json::to_vec(entry) {
        let _ = fs::write(path, json);
    }
}

async fn fetch_frankfurter_rate(
    client: &reqwest::Client,
    from: &str,
    to: &str,
    today: i32,
) -> Result<CachedCurrencyRate, VnCoreError> {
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
    let dto: FrankfurterRateDto = resp
        .json()
        .await
        .map_err(|e| VnCoreError::Failure(format!("currency JSON error: {e}")))?;
    let rate = dto
        .rate
        .filter(|r| r.is_finite() && *r > 0.0)
        .ok_or_else(|| VnCoreError::Failure("missing positive currency rate".to_owned()))?;
    let date_day = dto
        .date
        .as_deref()
        .and_then(parse_iso_date_day_number)
        .unwrap_or(today);
    Ok(CachedCurrencyRate {
        base: dto.base.unwrap_or_else(|| from.to_owned()),
        quote: dto.quote.unwrap_or_else(|| to.to_owned()),
        rate,
        date_day,
        checked_day: today,
    })
}

/// Inputs for [`convert_selected_price_async`].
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

async fn resolve_currency_rate(
    client: &reqwest::Client,
    cache_dir: &Path,
    from: &str,
    to: &str,
) -> Result<CachedCurrencyRate, VnCoreError> {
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
    if let Some(cached) = read_cached_rate(cache_dir, from, to, today) {
        return Ok(cached);
    }
    let fetched = fetch_frankfurter_rate(client, from, to, today).await?;
    write_cached_rate(cache_dir, &fetched);
    Ok(fetched)
}

/// Converts a selected price string against cached or live Frankfurter v2 exchange rates.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] for non-price text or [`VnCoreError::Failure`] on HTTP errors.
pub async fn convert_selected_price_async(
    client: &reqwest::Client,
    cache_dir: &Path,
    input: PriceConvertInput<'_>,
) -> Result<CurrencyConversionResult, VnCoreError> {
    let parsed =
        try_parse_selected_price(input.text, input.source_lang, "", input.override_currency)
            .ok_or(VnCoreError::InvalidArg(
                "selected text is not a valid price",
            ))?;
    let entry =
        resolve_currency_rate(client, cache_dir, &parsed.currency, input.target_currency).await?;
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

fn slugify_model_id(source_path: &Path) -> Result<(String, String), VnCoreError> {
    let stem = source_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("model");
    let slug: String = stem
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() {
                ch.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let model_id = format!("custom-{}", slug.trim_matches('-'));
    if !is_valid_custom_model_id(&model_id) {
        return Err(VnCoreError::InvalidArg("derived custom model id invalid"));
    }
    let file_name = source_path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or(VnCoreError::InvalidArg("invalid GGUF file name"))?
        .to_owned();
    Ok((model_id, file_name))
}

/// Validates and imports a user-provided custom GGUF file on disk.
///
/// # Errors
/// Returns `ModelInvalid` if GGUF verification fails or `Failure` on copy errors.
pub fn import_custom_gguf(
    source_path: &Path,
    models_root: &Path,
    prompt_kind: PromptKind,
) -> Result<CustomModelProfile, VnCoreError> {
    let (model_id, file_name) = slugify_model_id(source_path)?;
    let (sha256, size_bytes) = hash_and_verify_gguf(source_path, None)?;
    let target_dir = models_root.join(&model_id);
    fs::create_dir_all(&target_dir)
        .map_err(|e| VnCoreError::Failure(format!("create model dir failed: {e}")))?;
    let dest = target_dir.join(&file_name);
    if dest != source_path {
        fs::copy(source_path, &dest)
            .map_err(|e| VnCoreError::Failure(format!("copy GGUF failed: {e}")))?;
    }
    let kind_str = match prompt_kind {
        PromptKind::General => "general",
        PromptKind::TranslateGemma => "translategemma",
        PromptKind::Hunyuan => "hunyuan",
    };
    Ok(CustomModelProfile {
        model_id,
        prompt_kind: kind_str.to_owned(),
        file_name,
        sha256,
        size_bytes,
    })
}

struct DownloadSpec<'a> {
    url: &'a str,
    part_path: &'a Path,
    max_bytes: u64,
    cancel: &'a AtomicBool,
}

async fn stream_response_to_part(
    mut resp: reqwest::Response,
    spec: &DownloadSpec<'_>,
    mut on_progress: impl FnMut(u64, u64),
) -> Result<(), VnCoreError> {
    let total = resp.content_length().unwrap_or(0);
    if total > spec.max_bytes {
        return Err(VnCoreError::LimitExceeded("download exceeds max bytes"));
    }
    if let Some(parent) = spec.part_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let mut out = File::create(spec.part_path)
        .map_err(|e| VnCoreError::Failure(format!("create .part failed: {e}")))?;
    let mut received = 0_u64;
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| VnCoreError::Failure(format!("stream read error: {e}")))?
    {
        if spec.cancel.load(Ordering::Acquire) {
            drop(out);
            let _ = fs::remove_file(spec.part_path);
            return Err(VnCoreError::Translation(TranslationError::Cancelled));
        }
        received = received.saturating_add(u64::try_from(chunk.len()).unwrap_or(0));
        if received > spec.max_bytes {
            drop(out);
            let _ = fs::remove_file(spec.part_path);
            return Err(VnCoreError::LimitExceeded("download stream exceeded limit"));
        }
        out.write_all(&chunk)
            .map_err(|e| VnCoreError::Failure(format!("write .part failed: {e}")))?;
        on_progress(received, total);
    }
    out.flush()
        .map_err(|e| VnCoreError::Failure(format!("flush .part failed: {e}")))
}

async fn download_to_part(
    client: &reqwest::Client,
    spec: &DownloadSpec<'_>,
    on_progress: impl FnMut(u64, u64),
) -> Result<(), VnCoreError> {
    let resp = client
        .get(spec.url)
        .timeout(DOWNLOAD_HTTP_TIMEOUT)
        .send()
        .await
        .map_err(|e| VnCoreError::Failure(format!("download HTTP error: {e}")))?;
    if !resp.status().is_success() {
        return Err(VnCoreError::Failure(format!(
            "download HTTP status {}",
            resp.status()
        )));
    }
    stream_response_to_part(resp, spec, on_progress).await
}

struct BuiltinDownloadPlan {
    url: String,
    dest: PathBuf,
    part: PathBuf,
    sha256_hex: &'static str,
}

fn plan_builtin_download(
    models_root: &Path,
    model_id: &str,
) -> Result<BuiltinDownloadPlan, VnCoreError> {
    let profile = BUILTIN_GGUF_CATALOG
        .iter()
        .find(|p| p.id == model_id)
        .ok_or(VnCoreError::InvalidArg("unknown built-in model_id"))?;
    let asset = profile
        .assets
        .first()
        .ok_or(VnCoreError::InvalidArg("model has no downloadable asset"))?;
    let url = format!(
        "https://huggingface.co/{}/resolve/{}/{}",
        profile.repo_id, profile.revision, asset.repo_path
    );
    let parsed =
        reqwest::Url::parse(&url).map_err(|_| VnCoreError::InvalidArg("invalid model URL"))?;
    let user_len = i32::try_from(parsed.username().len()).unwrap_or(1);
    let allowed = is_allowed_model_download_uri(
        parsed.scheme(),
        user_len,
        parsed.port().is_none(),
        parsed.host_str().unwrap_or(""),
    );
    if !allowed {
        return Err(VnCoreError::Unauthorized("disallowed model download URI"));
    }
    let dest_dir = models_root.join(profile.id);
    Ok(BuiltinDownloadPlan {
        url,
        dest: dest_dir.join(asset.name),
        part: dest_dir.join(format!("{}.part", asset.name)),
        sha256_hex: asset.sha256_hex,
    })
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

/// Downloads and verifies a built-in catalog model while emitting byte-progress updates.
///
/// # Errors
/// Returns `InvalidArg` for unknown IDs, `Unauthorized` for untrusted URIs, or `ModelInvalid`/`Failure`.
pub async fn download_builtin_model_with_progress(
    client: &reqwest::Client,
    req: BuiltinModelDownloadReq<'_>,
    on_progress: impl FnMut(u64, u64),
) -> Result<PathBuf, VnCoreError> {
    let plan = plan_builtin_download(req.models_root, req.model_id)?;
    download_to_part(
        client,
        &DownloadSpec {
            url: &plan.url,
            part_path: &plan.part,
            max_bytes: 16 * 1024 * 1024 * 1024_u64,
            cancel: req.cancel,
        },
        on_progress,
    )
    .await?;
    if let Err(err) = hash_and_verify_gguf(&plan.part, Some(plan.sha256_hex)) {
        let _ = fs::remove_file(&plan.part);
        return Err(err);
    }
    fs::rename(&plan.part, &plan.dest)
        .map_err(|e| VnCoreError::Failure(format!("rename model failed: {e}")))?;
    Ok(plan.dest)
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
        fs::write(runtime_dir.join(&name), bytes)
            .map_err(|e| VnCoreError::Failure(format!("write runtime asset failed: {e}")))?;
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
    let user_len = i32::try_from(parsed.username().len()).unwrap_or(1);
    let allowed = is_allowed_runtime_download_uri(
        parsed.scheme(),
        user_len,
        parsed.port().is_none(),
        parsed.host_str().unwrap_or(""),
    );
    if !allowed {
        return Err(VnCoreError::Unauthorized("disallowed runtime URI"));
    }
    let part = runtime_dir.join("runtime.nupkg.part");
    download_to_part(
        client,
        &DownloadSpec {
            url,
            part_path: &part,
            max_bytes: MAX_RUNTIME_NUPKG_BYTES,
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
    fn parse_iso_date_matches_unix_days() {
        assert_eq!(parse_iso_date_day_number("1970-01-01"), Some(0));
        assert_eq!(parse_iso_date_day_number("1970-01-02"), Some(1));
        assert_eq!(parse_iso_date_day_number("2026-01-01"), Some(20_454));
        assert_eq!(parse_iso_date_day_number("bad"), None);
    }
}
