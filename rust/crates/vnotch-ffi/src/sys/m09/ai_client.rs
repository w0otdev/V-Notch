//! Reqwest HTTP/2 + `SChannel` TLS AI client for `OpenAI`, Gemini, Claude, and `DeepSeek` SSE/non-streaming + balance.

use std::collections::HashMap;
use std::ptr::null_mut;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use parking_lot::Mutex;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use vnotch_core::VnCoreError;
use vnotch_core::spotlight::{
    AiProvider, AiRequestParams, AiUsageSnapshot, SpotlightAiMessage, SseDecodedEvent,
    SseStreamDecoder, build_ai_request_spec, extract_response_text, format_deepseek_balance,
    prune_chat_request_context, resolve_provider_error, validate_api_key,
};
use windows_sys::Win32::Security::Cryptography::{
    BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom,
};
use zeroize::Zeroizing;

use crate::events::EventQueue;

use super::events::SpotlightEvent;
use super::shared_tokio_runtime;

const AI_REQUEST_TIMEOUT_SECS: u64 = 90;
const AI_STREAM_IDLE_TIMEOUT_SECS: u64 = 30;
const DEEPSEEK_BALANCE_URL: &str = "https://api.deepseek.com/user/balance";
const MAX_503_RETRIES: usize = 2;
const MAX_RETRY_AFTER_SECS: u64 = 15;
const MAX_NON_STREAM_BODY_BYTES: usize = 4 * 1024 * 1024;
const MAX_BALANCE_BODY_BYTES: usize = 64 * 1024;

/// JSON request DTO accepted by `vn_spotlight_ai_start_stream` and `vn_spotlight_ai_send_once`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiChatRequestDto {
    /// Provider name (`"OpenAI"`, `"Gemini"`, `"Claude"`, `"DeepSeek"`).
    pub provider: String,
    /// User API key (wrapped in `Zeroizing` after deserialization).
    pub api_key: String,
    /// Configured model ID.
    pub model: String,
    /// Raw conversation messages (pruned internally before send).
    pub messages: Vec<SpotlightAiMessage>,
    /// Optional URL override (used by local HTTP integration tests).
    #[serde(default)]
    pub endpoint_override: Option<String>,
    /// Optional idle timeout override in milliseconds (testing helper).
    #[serde(default)]
    pub idle_timeout_ms: Option<u64>,
}

/// JSON response DTO returned by `vn_spotlight_ai_send_once`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AiOnceResponseDto {
    /// Extracted assistant text.
    pub text: String,
    /// Parsed usage metadata.
    pub usage: AiUsageSnapshot,
}

/// Persistent Spotlight AI HTTP client managing streaming cancellations and `EventQueue` emission.
pub struct SpotlightAiClient {
    http: reqwest::Client,
    queue: Arc<EventQueue<SpotlightEvent>>,
    next_id: AtomicU64,
    active: Arc<Mutex<HashMap<u64, watch::Sender<bool>>>>,
}

impl SpotlightAiClient {
    /// Creates a new [`SpotlightAiClient`] using `schannel` TLS (`native-tls`) and system proxy.
    ///
    /// # Errors
    /// Returns [`VnCoreError::Failure`] if building the `reqwest::Client` fails.
    pub fn new(queue: Arc<EventQueue<SpotlightEvent>>) -> Result<Self, VnCoreError> {
        let http = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(AI_REQUEST_TIMEOUT_SECS))
            .build()
            .map_err(|e| VnCoreError::Failure(format!("reqwest init failed: {e}")))?;
        Ok(Self {
            http,
            queue,
            next_id: AtomicU64::new(1),
            active: Arc::new(Mutex::new(HashMap::new())),
        })
    }

    /// Starts an asynchronous SSE stream emitting deltas/completion/errors on `self.queue`.
    ///
    /// Cancels any previously active stream before launching the replacement stream.
    ///
    /// # Errors
    /// Returns [`VnCoreError::InvalidArg`], [`VnCoreError::Unauthorized`], or [`VnCoreError::Failure`].
    pub fn start_stream(&self, req_json: &str) -> Result<u64, VnCoreError> {
        let prepared = prepare_request(req_json, true)?;
        let request_id = self.next_id.fetch_add(1, Ordering::AcqRel);
        let (tx, rx) = watch::channel(false);
        let prior: Vec<_> = {
            let mut active_guard = self.active.lock();
            let prev: Vec<_> = active_guard.drain().collect();
            active_guard.insert(request_id, tx);
            prev
        };
        for (_, old_tx) in prior {
            let _ = old_tx.send(true);
        }

        let rt = shared_tokio_runtime()?;
        let client = self.http.clone();
        let queue = Arc::clone(&self.queue);
        let active = Arc::clone(&self.active);
        let ctx = StreamCtx {
            client,
            queue,
            request_id,
            prep: prepared,
        };
        let _handle = rt.spawn(async move {
            let mut cancelled = rx.clone();
            tokio::select! {
                biased;
                _ = cancelled.changed() => {}
                () = run_stream_task(ctx, rx) => {}
            }
            active.lock().remove(&request_id);
        });
        Ok(request_id)
    }

    /// Signals cancellation for an in-flight stream (`true` if found active).
    #[must_use]
    pub fn cancel_stream(&self, request_id: u64) -> bool {
        if let Some(tx) = self.active.lock().remove(&request_id) {
            let _ = tx.send(true);
            true
        } else {
            false
        }
    }

    /// Executes a blocking non-streaming chat completion request and returns JSON [`AiOnceResponseDto`].
    ///
    /// # Errors
    /// Returns [`VnCoreError::InvalidArg`], [`VnCoreError::Unauthorized`], or [`VnCoreError::Failure`].
    pub fn send_once(&self, req_json: &str) -> Result<String, VnCoreError> {
        let prepared = prepare_request(req_json, false)?;
        let rt = shared_tokio_runtime()?;
        let (_tx, rx) = watch::channel(false);
        let client = self.http.clone();
        rt.block_on(execute_non_stream(&client, prepared, rx))
    }

    /// Fetches and formats the `DeepSeek` balance string (`GET /user/balance`).
    ///
    /// # Errors
    /// Returns [`VnCoreError::Unauthorized`] or [`VnCoreError::Failure`].
    pub fn get_balance(&self, api_key: &str) -> Result<String, VnCoreError> {
        self.fetch_balance_url(api_key, DEEPSEEK_BALANCE_URL)
    }

    /// Asynchronous counterpart for the native Spotlight footer. Dropping the
    /// future cancels the HTTP read when the account or privacy mode changes.
    ///
    /// # Errors
    /// Returns an authorization, transport or response format error.
    pub async fn get_balance_async(&self, api_key: &str) -> Result<String, VnCoreError> {
        if !validate_api_key(api_key) {
            return Err(VnCoreError::Unauthorized("spotlight.ai.authError"));
        }
        fetch_balance_async(&self.http, api_key.trim(), DEEPSEEK_BALANCE_URL).await
    }

    /// Fetches and formats balance from an explicit test loopback URL.
    ///
    /// # Errors
    /// Returns [`VnCoreError::InvalidArg`], [`VnCoreError::Unauthorized`], or [`VnCoreError::Failure`].
    #[cfg(test)]
    pub fn get_balance_at(&self, api_key: &str, url: &str) -> Result<String, VnCoreError> {
        validate_test_loopback_url(url)?;
        self.fetch_balance_url(api_key, url)
    }

    fn fetch_balance_url(&self, api_key: &str, url: &str) -> Result<String, VnCoreError> {
        let key = Zeroizing::new(api_key.trim().to_owned());
        if !validate_api_key(&key) {
            return Err(VnCoreError::Unauthorized("spotlight.ai.authError"));
        }
        let rt = shared_tokio_runtime()?;
        let client = self.http.clone();
        let target = url.to_owned();
        rt.block_on(async move { fetch_balance_async(&client, &key, &target).await })
    }
}

struct PreparedAiRequest {
    provider: AiProvider,
    url: String,
    headers: HeaderMap,
    body: serde_json::Value,
    idle_timeout: Duration,
}

fn prepare_request(req_json: &str, streaming: bool) -> Result<PreparedAiRequest, VnCoreError> {
    let dto: AiChatRequestDto = serde_json::from_str(req_json)
        .map_err(|_| VnCoreError::InvalidArg("malformed AI request JSON"))?;
    let key = Zeroizing::new(dto.api_key);
    let provider = AiProvider::parse(&dto.provider)
        .ok_or(VnCoreError::InvalidArg("unsupported AI provider"))?;
    let pruned = prune_chat_request_context(&dto.messages);
    let spec = build_ai_request_spec(AiRequestParams {
        provider,
        api_key: &key,
        model: &dto.model,
        history: &pruned,
        streaming,
    })?;
    let mut headers = HeaderMap::new();
    for (name, val) in spec.headers {
        if let (Ok(hn), Ok(hv)) = (
            HeaderName::from_bytes(name.as_bytes()),
            HeaderValue::from_str(&val),
        ) {
            headers.insert(hn, hv);
        }
    }
    let url = resolve_endpoint_url(dto.endpoint_override, spec.url)?;
    let idle_ms = dto
        .idle_timeout_ms
        .unwrap_or(AI_STREAM_IDLE_TIMEOUT_SECS * 1000)
        .clamp(50, AI_REQUEST_TIMEOUT_SECS * 1000);
    Ok(PreparedAiRequest {
        provider,
        url,
        headers,
        body: spec.body,
        idle_timeout: Duration::from_millis(idle_ms),
    })
}

fn resolve_endpoint_url(
    endpoint_override: Option<String>,
    default_url: String,
) -> Result<String, VnCoreError> {
    let Some(override_url) = endpoint_override else {
        return Ok(default_url);
    };
    #[cfg(not(test))]
    {
        let _ = override_url;
        Err(VnCoreError::InvalidArg(
            "endpoint_override is only permitted in test builds",
        ))
    }
    #[cfg(test)]
    {
        validate_test_loopback_url(&override_url)?;
        Ok(override_url)
    }
}

#[cfg(test)]
fn validate_test_loopback_url(raw: &str) -> Result<(), VnCoreError> {
    let url =
        reqwest::Url::parse(raw).map_err(|_| VnCoreError::InvalidArg("invalid endpoint URL"))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(VnCoreError::InvalidArg("unsupported endpoint scheme"));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(VnCoreError::InvalidArg("endpoint credentials forbidden"));
    }
    if !matches!(url.host_str(), Some("127.0.0.1" | "::1" | "[::1]")) {
        return Err(VnCoreError::InvalidArg(
            "endpointOverride restricted to loopback IP in tests",
        ));
    }
    Ok(())
}

async fn send_with_503_retry(
    client: &reqwest::Client,
    prep: &PreparedAiRequest,
    cancel_rx: &mut watch::Receiver<bool>,
) -> Result<reqwest::Response, (String, String)> {
    for attempt in 0..=MAX_503_RETRIES {
        if *cancel_rx.borrow() {
            return Err(("spotlight.ai.cancelled".to_owned(), "cancelled".to_owned()));
        }
        let req = client
            .post(&prep.url)
            .headers(prep.headers.clone())
            .json(&prep.body);
        let resp = tokio::select! {
            r = req.send() => r.map_err(|e| map_reqwest_error(&e, false)),
            _ = cancel_rx.changed() => {
                return Err(("spotlight.ai.cancelled".to_owned(), "cancelled".to_owned()));
            }
        }?;
        let status = resp.status().as_u16();
        if status != 503 || attempt >= MAX_503_RETRIES {
            return Ok(resp);
        }
        let delay = compute_503_delay(resp.headers(), attempt);
        if delay > Duration::from_secs(MAX_RETRY_AFTER_SECS) {
            return Ok(resp);
        }
        tokio::select! {
            () = tokio::time::sleep(delay.max(Duration::from_secs(1))) => {}
            _ = cancel_rx.changed() => {
                return Err(("spotlight.ai.cancelled".to_owned(), "cancelled".to_owned()));
            }
        }
    }
    Err((
        "spotlight.ai.networkError".to_owned(),
        "retry exhausted".to_owned(),
    ))
}

fn compute_503_delay(headers: &HeaderMap, attempt: usize) -> Duration {
    if let Some(raw) = headers
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
    {
        if let Ok(secs) = raw.trim().parse::<u64>() {
            return Duration::from_secs(secs);
        }
        if let Some(target_unix_s) = parse_http_date_unix_secs(raw) {
            let now_s = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX));
            let delta_s = u64::try_from(target_unix_s.saturating_sub(now_s)).unwrap_or(0);
            return Duration::from_secs(delta_s);
        }
    }
    let base_secs = 2u64.saturating_mul(1u64 << attempt.min(4));
    let jitter_ms = csprng_jitter_ms();
    Duration::from_millis(base_secs.saturating_mul(1000).saturating_add(jitter_ms))
}

fn csprng_jitter_ms() -> u64 {
    let mut raw = [0u8; 4];
    // SAFETY: `raw` is a valid 4-byte stack buffer populated by the system preferred RNG.
    let status = unsafe {
        BCryptGenRandom(
            null_mut(),
            raw.as_mut_ptr(),
            4,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status == 0 {
        u64::from(u32::from_le_bytes(raw) % 1000)
    } else {
        0
    }
}

fn parse_http_date_unix_secs(raw: &str) -> Option<i64> {
    let trimmed = raw.trim();
    let after_day = trimmed
        .split_once(',')
        .map_or(trimmed, |(_, rest)| rest)
        .trim();
    let mut parts = after_day.split_whitespace();
    let day = parts.next()?.parse::<i64>().ok()?;
    let month = parse_http_month(parts.next()?)?;
    let year = parts.next()?.parse::<i64>().ok()?;
    let time_str = parts.next()?;
    let zone = parts.next()?;
    if !zone.eq_ignore_ascii_case("GMT") && !zone.eq_ignore_ascii_case("UTC") {
        return None;
    }
    let mut hms = time_str.split(':');
    let hh = hms.next()?.parse::<i64>().ok()?;
    let mm = hms.next()?.parse::<i64>().ok()?;
    let ss = hms.next()?.parse::<i64>().ok()?;
    if !(1970..=9999).contains(&year) || !(1..=31).contains(&day) || hh > 23 || mm > 59 || ss > 59 {
        return None;
    }
    let days = days_from_civil(year, month, day);
    days.checked_mul(86_400)?
        .checked_add(hh * 3600 + mm * 60 + ss)
}

fn parse_http_month(m: &str) -> Option<i64> {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    MONTHS
        .iter()
        .position(|&name| name.eq_ignore_ascii_case(m))
        .and_then(|idx| i64::try_from(idx + 1).ok())
}

const fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = year - if month <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m_adj = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * m_adj + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

struct StreamCtx {
    client: reqwest::Client,
    queue: Arc<EventQueue<SpotlightEvent>>,
    request_id: u64,
    prep: PreparedAiRequest,
}

impl Drop for SpotlightAiClient {
    fn drop(&mut self) {
        // Release stream tasks waiting for capacity after the last consumer closes.
        for (_, cancel) in self.active.lock().drain() {
            let _ = cancel.send(true);
        }
    }
}

async fn run_stream_task(ctx: StreamCtx, mut cancel_rx: watch::Receiver<bool>) {
    let resp = match send_with_503_retry(&ctx.client, &ctx.prep, &mut cancel_rx).await {
        Ok(r) => r,
        Err((key, diag)) => {
            emit_stream_error(&ctx.queue, ctx.request_id, key, diag).await;
            return;
        }
    };
    let status = resp.status().as_u16();
    if !(200..300).contains(&status) {
        let (key, diag) = resolve_provider_error(i32::from(status), true);
        emit_stream_error(&ctx.queue, ctx.request_id, key.to_owned(), diag).await;
        return;
    }
    let header_usage = extract_header_usage(ctx.prep.provider, resp.headers());
    let mut state = StreamDecodeState {
        decoder: SseStreamDecoder::new(ctx.prep.provider, header_usage.clone()),
        latest_usage: header_usage,
        completed_emitted: false,
        events: Vec::with_capacity(8),
    };
    drive_sse_chunks(resp, &ctx, &mut state, &mut cancel_rx).await;
}

struct StreamDecodeState {
    decoder: SseStreamDecoder,
    latest_usage: AiUsageSnapshot,
    completed_emitted: bool,
    events: Vec<SseDecodedEvent>,
}

async fn drive_sse_chunks(
    mut resp: reqwest::Response,
    ctx: &StreamCtx,
    state: &mut StreamDecodeState,
    cancel_rx: &mut watch::Receiver<bool>,
) {
    while !state.decoder.completed {
        let next = tokio::select! {
            chunk_res = tokio::time::timeout(ctx.prep.idle_timeout, resp.chunk()) => chunk_res,
            _ = cancel_rx.changed() => { return; }
        };
        let bytes = match unpack_stream_chunk(next, state.decoder.received_delta, ctx).await {
            ChunkOutcome::Bytes(b) => b,
            ChunkOutcome::Eof => break,
            ChunkOutcome::Abort => return,
        };
        if let Err(err) = state.decoder.feed_bytes(&bytes, &mut state.events) {
            let (key, diag) = extract_sse_error(&err, "spotlight.ai.streamInterrupted");
            emit_stream_error(&ctx.queue, ctx.request_id, key, diag).await;
            return;
        }
        flush_decoded_events(&ctx.queue, ctx.request_id, state).await;
    }
    finish_sse_stream(ctx, state).await;
}

async fn finish_sse_stream(ctx: &StreamCtx, state: &mut StreamDecodeState) {
    if let Err(err) = state.decoder.finish(&mut state.events) {
        let (key, diag) = extract_sse_error(&err, "spotlight.ai.streamInterrupted");
        emit_stream_error(&ctx.queue, ctx.request_id, key, diag).await;
        return;
    }
    flush_decoded_events(&ctx.queue, ctx.request_id, state).await;
    if state.completed_emitted {
        return;
    }
    if !state.decoder.received_delta || !state.decoder.completed {
        let (key, reason) = if state.decoder.received_delta {
            (
                "spotlight.ai.networkError",
                "AI stream ended before completion",
            )
        } else {
            ("spotlight.ai.emptyError", "empty AI stream response")
        };
        emit_stream_error(
            &ctx.queue,
            ctx.request_id,
            key.to_owned(),
            reason.to_owned(),
        )
        .await;
        return;
    }
    emit_completion(&ctx.queue, ctx.request_id, &state.latest_usage).await;
    state.completed_emitted = true;
}

async fn emit_completion(
    queue: &EventQueue<SpotlightEvent>,
    request_id: u64,
    usage: &AiUsageSnapshot,
) {
    queue
        .push_when_available(SpotlightEvent::AiStreamCompleted {
            request_id,
            usage: usage.clone(),
        })
        .await;
}

fn extract_sse_error(err: &VnCoreError, default_key: &str) -> (String, String) {
    let msg = err.to_string();
    if let Some((key, diag)) = msg.split_once('|')
        && key.starts_with("spotlight.ai.")
    {
        return (key.to_owned(), diag.to_owned());
    }
    if msg.starts_with("spotlight.ai.") {
        return (msg.clone(), msg);
    }
    (default_key.to_owned(), msg)
}

enum ChunkOutcome<T> {
    Bytes(T),
    Eof,
    Abort,
}

async fn unpack_stream_chunk<T>(
    next: Result<Result<Option<T>, reqwest::Error>, tokio::time::error::Elapsed>,
    received_delta: bool,
    ctx: &StreamCtx,
) -> ChunkOutcome<T> {
    match next {
        Ok(Ok(Some(b))) => ChunkOutcome::Bytes(b),
        Ok(Ok(None)) => ChunkOutcome::Eof,
        Ok(Err(e)) => {
            let (k, d) = map_reqwest_error(&e, received_delta);
            emit_stream_error(&ctx.queue, ctx.request_id, k, d).await;
            ChunkOutcome::Abort
        }
        Err(_) => {
            emit_stream_error(
                &ctx.queue,
                ctx.request_id,
                "spotlight.ai.timeout".to_owned(),
                "stream idle timeout".to_owned(),
            )
            .await;
            ChunkOutcome::Abort
        }
    }
}

async fn flush_decoded_events(
    queue: &EventQueue<SpotlightEvent>,
    request_id: u64,
    state: &mut StreamDecodeState,
) {
    let mut events = state.events.drain(..).peekable();
    while let Some(event) = events.next() {
        let output = match event {
            SseDecodedEvent::Delta(mut delta) => {
                while let Some(SseDecodedEvent::Delta(next)) = events.peek() {
                    delta.push_str(next);
                    let _ = events.next();
                }
                SpotlightEvent::AiStreamDelta { request_id, delta }
            }
            SseDecodedEvent::Usage(usage) => {
                state.latest_usage = usage;
                continue;
            }
            SseDecodedEvent::GeminiParts(parts) => {
                SpotlightEvent::AiStreamGeminiParts { request_id, parts }
            }
            SseDecodedEvent::Completed => {
                if !state.completed_emitted {
                    emit_completion(queue, request_id, &state.latest_usage).await;
                }
                state.completed_emitted = true;
                continue;
            }
        };
        queue.push_when_available(output).await;
    }
}

async fn emit_stream_error(
    queue: &EventQueue<SpotlightEvent>,
    request_id: u64,
    message_key: String,
    diagnostic: String,
) {
    queue
        .push_when_available(SpotlightEvent::AiStreamError {
            request_id,
            message_key,
            diagnostic,
        })
        .await;
}

async fn read_bounded_body(
    mut resp: reqwest::Response,
    max_bytes: usize,
    limit_msg: &'static str,
) -> Result<Vec<u8>, VnCoreError> {
    if resp
        .content_length()
        .is_some_and(|len| !usize::try_from(len).is_ok_and(|n| n <= max_bytes))
    {
        return Err(VnCoreError::LimitExceeded(limit_msg));
    }
    let cap = resp
        .content_length()
        .and_then(|len| usize::try_from(len).ok())
        .map_or(4096, |n| n.min(max_bytes));
    let mut bytes = Vec::with_capacity(cap);
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| VnCoreError::Failure(format!("read failed: {e}")))?
    {
        if bytes.len().saturating_add(chunk.len()) > max_bytes {
            return Err(VnCoreError::LimitExceeded(limit_msg));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

async fn execute_non_stream(
    client: &reqwest::Client,
    prep: PreparedAiRequest,
    mut cancel_rx: watch::Receiver<bool>,
) -> Result<String, VnCoreError> {
    let resp = send_with_503_retry(client, &prep, &mut cancel_rx)
        .await
        .map_err(|(k, d)| VnCoreError::Failure(format!("{k}: {d}")))?;
    let status = resp.status().as_u16();
    let header_usage = extract_header_usage(prep.provider, resp.headers());
    if !(200..300).contains(&status) {
        let (key, diag) = resolve_provider_error(i32::from(status), false);
        return Err(VnCoreError::Failure(format!("{key}: {diag}")));
    }
    let bytes = read_bounded_body(
        resp,
        MAX_NON_STREAM_BODY_BYTES,
        "AI response exceeded 4 MiB",
    )
    .await?;
    let body_str = std::str::from_utf8(&bytes)
        .map_err(|_| VnCoreError::Failure("AI response invalid UTF-8".to_owned()))?;
    let text = extract_response_text(body_str, prep.provider)
        .ok_or_else(|| VnCoreError::Failure("AI response missing text".to_owned()))?;
    let mut usage = header_usage;
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(body_str) {
        let _ = usage.update_from_json(&val, prep.provider);
    }
    serde_json::to_string(&AiOnceResponseDto { text, usage })
        .map_err(|e| VnCoreError::Failure(format!("serialize failed: {e}")))
}

async fn fetch_balance_async(
    client: &reqwest::Client,
    api_key: &str,
    url: &str,
) -> Result<String, VnCoreError> {
    let resp = client
        .get(url)
        .bearer_auth(api_key)
        .send()
        .await
        .map_err(|e| VnCoreError::Failure(format!("balance request failed: {e}")))?;
    let status = resp.status().as_u16();
    if !(200..300).contains(&status) {
        let (key, diag) = resolve_provider_error(i32::from(status), false);
        return Err(VnCoreError::Failure(format!("{key}: {diag}")));
    }
    let bytes = read_bounded_body(
        resp,
        MAX_BALANCE_BODY_BYTES,
        "balance response exceeded 64 KiB",
    )
    .await?;
    let body = std::str::from_utf8(&bytes)
        .map_err(|_| VnCoreError::Failure("balance response invalid UTF-8".to_owned()))?;
    format_deepseek_balance(body)
}

fn extract_header_usage(provider: AiProvider, headers: &HeaderMap) -> AiUsageSnapshot {
    AiUsageSnapshot::from_headers(provider, |k| headers.get(k).and_then(|v| v.to_str().ok()))
}

fn map_reqwest_error(err: &reqwest::Error, received_delta: bool) -> (String, String) {
    if err.is_timeout() {
        (
            "spotlight.ai.timeout".to_owned(),
            "request timeout".to_owned(),
        )
    } else if received_delta {
        (
            "spotlight.ai.streamInterrupted".to_owned(),
            "stream interrupted".to_owned(),
        )
    } else {
        (
            "spotlight.ai.networkError".to_owned(),
            "network error".to_owned(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(miri))]
    #[tokio::test]
    async fn balance_response_preserves_utf8_without_legacy_charset_decoder() {
        use std::io::{Read as _, Write as _};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            stream
                .set_write_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut request = [0_u8; 2048];
            assert!(stream.read(&mut request).unwrap() > 0);
            // Unicode whitespace must survive UTF-8 decoding for the amount to parse.
            let body = "{\"balance_infos\":[{\"currency\":\"CNY\",\"total_balance\":\"\u{2003}12.50\u{2003}\"}]}";
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        });
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();
        let balance = fetch_balance_async(&client, "test-key", &format!("http://{addr}/balance"))
            .await
            .unwrap();
        server.join().unwrap();
        assert_eq!(balance, "12.50 CNY");
    }

    #[test]
    fn http_date_parser_rejects_huge_year_overflow_and_accepts_imf_fixdate() {
        assert_eq!(
            parse_http_date_unix_secs("Thu, 01 Jan 1970 00:00:00 GMT"),
            Some(0)
        );
        assert!(parse_http_date_unix_secs("Sun, 06 Nov 1994 08:49:37 GMT").is_some());
        assert_eq!(
            parse_http_date_unix_secs("Sun, 06 Nov 999999999999999999 08:49:37 GMT"),
            None
        );
        assert_eq!(
            parse_http_date_unix_secs("Sun, 06 Nov 10000 08:49:37 GMT"),
            None
        );
        assert_eq!(
            parse_http_date_unix_secs("Wed, 31 Dec 1969 23:59:59 GMT"),
            None
        );
    }

    #[tokio::test]
    async fn full_queue_delivers_deltas_and_completion_in_order() {
        let queue = EventQueue::new(1, 0, 0);
        let mut state = StreamDecodeState {
            decoder: SseStreamDecoder::new(AiProvider::Gemini, AiUsageSnapshot::default()),
            events: vec![
                SseDecodedEvent::Delta("a".into()),
                SseDecodedEvent::Delta("b".into()),
                SseDecodedEvent::Completed,
            ],
            latest_usage: AiUsageSnapshot::default(),
            completed_emitted: false,
        };
        let mut drained = Vec::new();
        let consume = async {
            while drained.len() < 2 {
                queue.drain_into(&mut drained, 1);
                tokio::task::yield_now().await;
            }
        };
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            tokio::join!(flush_decoded_events(&queue, 42, &mut state), consume);
        })
        .await
        .unwrap();
        assert!(
            matches!(&drained[0], SpotlightEvent::AiStreamDelta { delta, .. } if delta == "ab")
        );
        assert!(matches!(
            &drained[1],
            SpotlightEvent::AiStreamCompleted { .. }
        ));
        assert!(state.completed_emitted);
    }

    #[tokio::test]
    async fn flush_decoded_events_emits_gemini_parts_event() {
        let queue = EventQueue::new(16, 0, 0);
        let mut decoder = SseStreamDecoder::new(AiProvider::Gemini, AiUsageSnapshot::default());
        let chunk = br#"data: {"candidates":[{"content":{"parts":[{"text":"hi","thoughtSignature":"sig-1"}]}}]}

"#;
        let mut events = Vec::new();
        decoder.feed_bytes(chunk, &mut events).unwrap();
        let mut state = StreamDecodeState {
            decoder,
            events,
            latest_usage: AiUsageSnapshot::default(),
            completed_emitted: false,
        };
        flush_decoded_events(&queue, 42, &mut state).await;
        let mut drained = Vec::new();
        let _ = queue.drain_into(&mut drained, 8);
        assert!(drained.iter().any(|e| matches!(
            e,
            SpotlightEvent::AiStreamGeminiParts { request_id: 42, parts } if !parts.is_empty()
        )));
        let json = serde_json::to_string(&drained).unwrap();
        assert!(json.contains("\"kind\":\"aiStreamGeminiParts\""));
        assert!(json.contains("\"parts\":["));
    }
}
