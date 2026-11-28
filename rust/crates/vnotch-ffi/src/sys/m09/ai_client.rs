//! Reqwest HTTP/2 + `SChannel` TLS AI client for `OpenAI`, Gemini, Claude, and `DeepSeek` SSE/non-streaming + balance.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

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
    /// # Errors
    /// Returns [`VnCoreError::InvalidArg`], [`VnCoreError::Unauthorized`], or [`VnCoreError::Failure`].
    pub fn start_stream(&self, req_json: &str) -> Result<u64, VnCoreError> {
        let prepared = prepare_request(req_json, true)?;
        let request_id = self.next_id.fetch_add(1, Ordering::AcqRel);
        let (tx, rx) = watch::channel(false);
        self.active.lock().insert(request_id, tx);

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
            run_stream_task(ctx, rx).await;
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
        self.get_balance_at(api_key, DEEPSEEK_BALANCE_URL)
    }

    /// Fetches and formats balance from an explicit URL (used by local HTTP tests).
    ///
    /// # Errors
    /// Returns [`VnCoreError::Unauthorized`] or [`VnCoreError::Failure`].
    pub fn get_balance_at(&self, api_key: &str, url: &str) -> Result<String, VnCoreError> {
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
    let url = dto.endpoint_override.unwrap_or(spec.url);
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
        && let Ok(secs) = raw.trim().parse::<u64>()
    {
        return Duration::from_secs(secs);
    }
    let backoff = 2u64.saturating_mul(1u64 << attempt.min(4));
    Duration::from_secs(backoff)
}

struct StreamCtx {
    client: reqwest::Client,
    queue: Arc<EventQueue<SpotlightEvent>>,
    request_id: u64,
    prep: PreparedAiRequest,
}

async fn run_stream_task(ctx: StreamCtx, mut cancel_rx: watch::Receiver<bool>) {
    let resp = match send_with_503_retry(&ctx.client, &ctx.prep, &mut cancel_rx).await {
        Ok(r) => r,
        Err((key, diag)) => {
            emit_stream_error(&ctx.queue, ctx.request_id, key, diag);
            return;
        }
    };
    let status = resp.status().as_u16();
    if !(200..300).contains(&status) {
        let (key, diag) = resolve_provider_error(i32::from(status), true);
        emit_stream_error(&ctx.queue, ctx.request_id, key.to_owned(), diag);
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
        let bytes = match unpack_stream_chunk(next, state.decoder.received_delta, ctx) {
            ChunkOutcome::Bytes(b) => b,
            ChunkOutcome::Eof => break,
            ChunkOutcome::Abort => return,
        };
        if let Err(err) = state.decoder.feed_bytes(&bytes, &mut state.events) {
            emit_stream_error(
                &ctx.queue,
                ctx.request_id,
                "spotlight.ai.streamInterrupted".to_owned(),
                err.to_string(),
            );
            return;
        }
        flush_decoded_events(&ctx.queue, ctx.request_id, state);
    }
    let _ = state.decoder.finish(&mut state.events);
    flush_decoded_events(&ctx.queue, ctx.request_id, state);
    if !state.completed_emitted {
        let _ = ctx.queue.push(SpotlightEvent::AiStreamCompleted {
            request_id: ctx.request_id,
            usage: state.latest_usage.clone(),
        });
    }
}

enum ChunkOutcome<T> {
    Bytes(T),
    Eof,
    Abort,
}

fn unpack_stream_chunk<T>(
    next: Result<Result<Option<T>, reqwest::Error>, tokio::time::error::Elapsed>,
    received_delta: bool,
    ctx: &StreamCtx,
) -> ChunkOutcome<T> {
    match next {
        Ok(Ok(Some(b))) => ChunkOutcome::Bytes(b),
        Ok(Ok(None)) => ChunkOutcome::Eof,
        Ok(Err(e)) => {
            let (k, d) = map_reqwest_error(&e, received_delta);
            emit_stream_error(&ctx.queue, ctx.request_id, k, d);
            ChunkOutcome::Abort
        }
        Err(_) => {
            emit_stream_error(
                &ctx.queue,
                ctx.request_id,
                "spotlight.ai.timeout".to_owned(),
                "stream idle timeout".to_owned(),
            );
            ChunkOutcome::Abort
        }
    }
}

fn flush_decoded_events(
    queue: &EventQueue<SpotlightEvent>,
    request_id: u64,
    state: &mut StreamDecodeState,
) {
    for ev in state.events.drain(..) {
        match ev {
            SseDecodedEvent::Delta(delta) => {
                let _ = queue.push(SpotlightEvent::AiStreamDelta { request_id, delta });
            }
            SseDecodedEvent::Usage(u) => state.latest_usage = u,
            SseDecodedEvent::GeminiParts(_) => {}
            SseDecodedEvent::Completed => {
                state.completed_emitted = true;
                let _ = queue.push(SpotlightEvent::AiStreamCompleted {
                    request_id,
                    usage: state.latest_usage.clone(),
                });
            }
        }
    }
}

fn emit_stream_error(
    queue: &EventQueue<SpotlightEvent>,
    request_id: u64,
    message_key: String,
    diagnostic: String,
) {
    let _ = queue.push(SpotlightEvent::AiStreamError {
        request_id,
        message_key,
        diagnostic,
    });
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
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| VnCoreError::Failure(format!("read failed: {e}")))?;
    if bytes.len() > MAX_NON_STREAM_BODY_BYTES {
        return Err(VnCoreError::LimitExceeded("AI response exceeded 4 MiB"));
    }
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
    let body = resp
        .text()
        .await
        .map_err(|e| VnCoreError::Failure(format!("balance body failed: {e}")))?;
    format_deepseek_balance(&body)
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
