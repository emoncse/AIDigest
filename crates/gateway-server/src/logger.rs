//! The audit-log pipeline: a bounded queue and the task that drains it.
//!
//! The request path's whole involvement is [`LogSink::emit`]: one `try_send`
//! onto a bounded channel, after the response has been handed to the
//! transport. It never awaits and never touches the database. If the queue is
//! full — the database is down or far behind — the event is dropped and
//! counted; a request is never made to wait for its own audit record.
//!
//! Everything expensive happens in [`run_writer`], on its own task: JSON
//! encoding, truncation, sanitising, and one multi-row `INSERT` per batch. A
//! batch is flushed when it reaches `LOG_BATCH_SIZE` events or
//! `LOG_FLUSH_INTERVAL_MS` after its first event arrived, whichever is first.

use std::borrow::Cow;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use chrono::Utc;
use gateway_core::adapter::truncate;
use gateway_core::routing::monotonic_ms;
use gateway_core::{ChatResponse, GatewayLog, ResponseCapture};
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::sync::{broadcast, mpsc};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::config::LogPipeline;
use crate::db::is_transient;
use crate::db::logs::{self, LogRow};
use crate::metrics::{LiveEvent, LiveMetrics, RequestSummary};

const PREVIEW_CHARS: usize = 300;
const ERROR_MESSAGE_CHARS: usize = 2_000;
const USER_AGENT_CHARS: usize = 500;
/// How much of an oversized body is kept as a readable preview.
const TRUNCATED_PREVIEW_BYTES: usize = 4 * 1024;
/// Delays before retrying a batch that failed for a transient reason.
const RETRY_DELAYS: [Duration; 3] = [Duration::from_millis(200), Duration::from_secs(1), Duration::from_secs(4)];

/// The sending half of the audit queue. Cheap to clone.
#[derive(Clone, Debug)]
pub struct LogSink {
    sender: mpsc::Sender<GatewayLog>,
    metrics: Arc<LiveMetrics>,
}

impl LogSink {
    pub fn channel(capacity: usize, metrics: Arc<LiveMetrics>) -> (Self, mpsc::Receiver<GatewayLog>) {
        let (sender, receiver) = mpsc::channel(capacity);
        (Self { sender, metrics }, receiver)
    }

    /// Queues an event without waiting. Never blocks, never fails the caller.
    pub fn emit(&self, log: GatewayLog) {
        match self.sender.try_send(log) {
            Ok(()) => {}
            Err(mpsc::error::TrySendError::Full(_)) => {
                let dropped = self.metrics.logs_dropped.fetch_add(1, Ordering::Relaxed) + 1;
                // Powers of two: loud at first, then quiet however long it lasts.
                if dropped.is_power_of_two() {
                    tracing::warn!(dropped, "audit log queue is full; events are being dropped");
                }
            }
            // Only during shutdown, after the writer has stopped.
            Err(mpsc::error::TrySendError::Closed(_)) => {}
        }
    }

    pub fn depth(&self) -> usize {
        self.sender.max_capacity().saturating_sub(self.sender.capacity())
    }

    pub fn capacity(&self) -> usize {
        self.sender.max_capacity()
    }
}

pub struct Writer {
    pub receiver: mpsc::Receiver<GatewayLog>,
    pub db: PgPool,
    pub metrics: Arc<LiveMetrics>,
    pub events: broadcast::Sender<LiveEvent>,
    pub pipeline: LogPipeline,
    pub shutdown: CancellationToken,
}

/// Drains the queue until shutdown, then flushes whatever is still in it.
pub async fn run_writer(mut writer: Writer) {
    let batch_size = writer.pipeline.batch_size;
    let mut batch: Vec<GatewayLog> = Vec::with_capacity(batch_size);

    loop {
        // Idle until the first event of the next batch.
        tokio::select! {
            biased;
            received = writer.receiver.recv_many(&mut batch, batch_size) => {
                if received == 0 {
                    break;
                }
            }
            () = writer.shutdown.cancelled() => break,
        }

        // Then give the rest of the batch one flush interval to show up.
        let deadline = Instant::now() + writer.pipeline.flush_interval;
        while batch.len() < batch_size {
            let room = batch_size - batch.len();
            tokio::select! {
                biased;
                received = writer.receiver.recv_many(&mut batch, room) => {
                    if received == 0 {
                        break;
                    }
                }
                () = tokio::time::sleep_until(deadline) => break,
                () = writer.shutdown.cancelled() => break,
            }
        }
        writer.flush(&mut batch).await;
    }

    // Shutdown: connections have already been drained, so whatever is queued
    // now is everything there will ever be.
    writer.flush(&mut batch).await;
    while let Ok(log) = writer.receiver.try_recv() {
        batch.push(log);
        if batch.len() >= batch_size {
            writer.flush(&mut batch).await;
        }
    }
    writer.flush(&mut batch).await;
    tracing::debug!("audit log writer stopped");
}

impl Writer {
    async fn flush(&mut self, batch: &mut Vec<GatewayLog>) {
        if batch.is_empty() {
            return;
        }
        let now_ms = monotonic_ms();
        let listening = self.events.receiver_count() > 0;
        let mut rows = Vec::with_capacity(batch.len());
        for log in batch.drain(..) {
            // The dashboard is fed before the database is, so that it stays
            // live while the database is slow.
            self.metrics.record(&log, now_ms);
            if listening {
                let _ = self.events.send(LiveEvent::Request(Arc::new(RequestSummary::of(&log))));
            }
            rows.push(to_row(log, self.pipeline.max_body_bytes));
        }
        self.persist(&rows).await;
    }

    async fn persist(&self, rows: &[LogRow]) {
        let total = rows.len() as u64;
        let mut delays = RETRY_DELAYS.iter();
        let error = loop {
            match logs::insert_batch(&self.db, rows).await {
                Ok(_) => {
                    self.metrics.logs_written.fetch_add(total, Ordering::Relaxed);
                    return;
                }
                Err(error) if is_transient(&error) => match delays.next() {
                    Some(delay) if !self.shutdown.is_cancelled() => {
                        tracing::warn!(%error, rows = total, "audit log insert failed; retrying");
                        tokio::time::sleep(*delay).await;
                    }
                    _ => {
                        // The database is unreachable. Dropping the batch is the
                        // only option that keeps memory bounded.
                        self.metrics.logs_failed.fetch_add(total, Ordering::Relaxed);
                        tracing::error!(%error, rows = total, "audit log batch dropped: database unavailable");
                        return;
                    }
                },
                Err(error) => break error,
            }
        };

        // The statement itself was rejected, which means one row is at fault.
        // Insert them one at a time so that it costs only itself.
        tracing::warn!(%error, rows = total, "audit log batch rejected; inserting rows individually");
        let mut written = 0_u64;
        let mut failed = 0_u64;
        for row in rows {
            let single = std::slice::from_ref(row);
            if logs::insert_batch(&self.db, single).await.is_ok() {
                written += 1;
                continue;
            }
            // Nearly always a payload `jsonb` will not take. Keep the record
            // of the request and give up only its bodies.
            match logs::insert_batch(&self.db, std::slice::from_ref(&without_payloads(row))).await {
                Ok(_) => written += 1,
                Err(error) => {
                    failed += 1;
                    tracing::error!(%error, request_id = %row.id, "audit log row dropped");
                }
            }
        }
        self.metrics.logs_written.fetch_add(written, Ordering::Relaxed);
        self.metrics.logs_failed.fetch_add(failed, Ordering::Relaxed);
    }
}

fn without_payloads(row: &LogRow) -> LogRow {
    let note = Some(r#"{"_unstorable":true}"#.to_owned());
    LogRow {
        request_body: row.request_body.as_ref().and(note.clone()),
        upstream_body: row.upstream_body.as_ref().and(note.clone()),
        response_body: row.response_body.as_ref().and(note),
        attempts: "[]".to_owned(),
        ..row.clone()
    }
}

/// Encodes an event for storage. This is where the serialisation that the
/// request path deliberately skipped finally happens.
fn to_row(log: GatewayLog, max_body_bytes: usize) -> LogRow {
    // Read while the record is still whole: its fields are moved out below.
    let attempt_count = i32::try_from(log.tried()).unwrap_or(i32::MAX);
    let (response_body, response_preview, response_finish) = match log.response {
        ResponseCapture::None => (None, None, None),
        ResponseCapture::Json(bytes) => {
            let parsed = serde_json::from_slice::<ChatResponse>(&bytes).ok().filter(|r| !r.choices.is_empty());
            let preview = parsed.as_ref().map(|r| r.first_text().into_owned());
            let finish = parsed.as_ref().and_then(|r| r.first_finish_reason().map(str::to_owned));
            (Some(json_column(&bytes, max_body_bytes)), preview, finish)
        }
        ResponseCapture::Stream(aggregate) => {
            let preview = aggregate.text().to_owned();
            let finish = aggregate.finish_reason().map(str::to_owned);
            let body = serde_json::to_vec(&aggregate.into_response()).unwrap_or_default();
            (Some(json_column(&body, max_body_bytes)), Some(preview), finish)
        }
    };

    let attempts = serde_json::to_string(&log.attempts).unwrap_or_else(|_| "[]".to_owned());
    let usage = log.usage.as_ref();

    LogRow {
        id: log.id,
        created_at: log.created_at,
        source: log.source.as_str().to_owned(),
        channel_id: log.channel_id,
        channel_name: clean_text(&log.channel_name, usize::MAX),
        routing_mode: log.routing_mode.as_str().to_owned(),
        provider_id: log.provider_id,
        provider_name: log.provider_name.as_deref().map(|name| clean_text(name, usize::MAX)),
        provider_kind: log.provider_kind.map(|kind| kind.as_str().to_owned()),
        model_requested: clean_text(&log.model_requested, 200),
        model_used: log.model_used.as_deref().map(|model| clean_text(model, 200)),
        stream: log.stream,
        status_code: i32::from(log.status_code),
        error_kind: log.error_kind.map(str::to_owned),
        error_message: log.error_message.as_deref().map(|message| clean_text(message, ERROR_MESSAGE_CHARS)),
        finish_reason: log.finish_reason.or(response_finish).map(|reason| clean_text(&reason, 100)),
        attempt_count,
        attempts: sanitize_json(&attempts).into_owned(),
        injection_mode: log.injection_mode.map(|mode| mode.as_str().to_owned()),
        injected_prompt: log.injected_prompt.as_deref().map(|prompt| clean_text(prompt, usize::MAX)),
        request_preview: log.request_preview.as_deref().map(|text| clean_text(text, PREVIEW_CHARS)),
        response_preview: response_preview.filter(|text| !text.is_empty()).map(|text| clean_text(&text, PREVIEW_CHARS)),
        request_body: log.request_body.as_deref().map(|bytes| json_column(bytes, max_body_bytes)),
        upstream_body: log.upstream_body.as_deref().map(|bytes| json_column(bytes, max_body_bytes)),
        response_body,
        ttft_ms: log.ttft_ms.map(clamp_i32),
        latency_ms: clamp_i32(log.latency_ms),
        overhead_us: clamp_i32(log.overhead_us),
        prompt_tokens: usage.map(|usage| clamp_i32(usage.prompt_tokens)),
        completion_tokens: usage.map(|usage| clamp_i32(usage.completion_tokens)),
        total_tokens: usage.map(|usage| clamp_i32(usage.total_tokens)),
        client_ip: log.client_ip.map(|ip| ip.to_string()),
        user_agent: log.user_agent.as_deref().map(|agent| clean_text(agent, USER_AGENT_CHARS)),
    }
}

fn clamp_i32(value: u64) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}

/// Text for a `TEXT` column: PostgreSQL rejects NUL, and nothing here needs
/// to be longer than `max_chars`.
fn clean_text(text: &str, max_chars: usize) -> String {
    let text = if text.contains('\0') { Cow::Owned(text.replace('\0', "")) } else { Cow::Borrowed(text) };
    if max_chars == usize::MAX { text.into_owned() } else { truncate(&text, max_chars) }
}

/// Turns captured bytes into a document `jsonb` is guaranteed to accept.
///
/// * Valid JSON within the size limit is stored as it was received.
/// * Oversized bodies (typically inline images) become a small envelope with
///   the original size and a readable prefix.
/// * Bytes that are not JSON at all — a request that failed to parse — are
///   kept as a string, so the audit trail shows what was actually sent.
fn json_column(bytes: &[u8], max_bytes: usize) -> String {
    if bytes.len() > max_bytes {
        let preview =
            String::from_utf8_lossy(bytes.get(..TRUNCATED_PREVIEW_BYTES.min(bytes.len())).unwrap_or_default());
        let envelope = json!({"_truncated": true, "_bytes": bytes.len(), "_preview": preview});
        return sanitize_json(&envelope.to_string()).into_owned();
    }
    match std::str::from_utf8(bytes) {
        // Parsed only to validate; the stored text is the original.
        Ok(text) if serde_json::from_str::<Value>(text).is_ok() => sanitize_json(text).into_owned(),
        _ => {
            let envelope = json!({"_invalid_json": true, "_raw": String::from_utf8_lossy(bytes)});
            sanitize_json(&envelope.to_string()).into_owned()
        }
    }
}

/// Replaces `\u0000` escapes, which are valid JSON but which `jsonb` refuses,
/// with U+FFFD. Only real escapes are touched: in `\\u0000` the backslash is
/// itself escaped and the rest is ordinary text.
fn sanitize_json(json: &str) -> Cow<'_, str> {
    const ESCAPE: &str = "\\u0000";
    if !json.contains(ESCAPE) {
        return Cow::Borrowed(json);
    }
    let mut out = String::with_capacity(json.len());
    let mut rest = json;
    while let Some(backslash) = rest.find('\\') {
        let (before, from_backslash) = rest.split_at(backslash);
        out.push_str(before);
        if from_backslash.starts_with(ESCAPE) {
            out.push_str("\\ufffd");
            rest = from_backslash.get(ESCAPE.len()..).unwrap_or_default();
        } else {
            // Copy the backslash together with the character it escapes, so
            // that the second half of `\\` is never read as starting an escape.
            let pair_len = from_backslash.chars().take(2).map(char::len_utf8).sum();
            let (pair, after) = from_backslash.split_at(pair_len);
            out.push_str(pair);
            rest = after;
        }
    }
    out.push_str(rest);
    Cow::Owned(out)
}

/// Periodically deletes audit rows older than the retention period.
pub async fn run_retention(db: PgPool, retention: Duration, shutdown: CancellationToken) {
    const CHUNK: i64 = 5_000;
    let mut interval = tokio::time::interval_at(Instant::now() + Duration::from_secs(60), Duration::from_secs(3600));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        tokio::select! {
            _ = interval.tick() => {}
            () = shutdown.cancelled() => return,
        }
        let Ok(retention) = chrono::Duration::from_std(retention) else { return };
        let cutoff = Utc::now() - retention;
        let mut deleted = 0_u64;
        loop {
            match logs::delete_older_than(&db, cutoff, CHUNK).await {
                Ok(0) => break,
                Ok(count) => deleted += count,
                Err(error) => {
                    tracing::warn!(%error, "audit log retention pass failed");
                    break;
                }
            }
            if shutdown.is_cancelled() {
                return;
            }
        }
        if deleted > 0 {
            tracing::info!(deleted, %cutoff, "expired audit log rows removed");
        }
    }
}

#[cfg(test)]
mod tests {
    use bytes::Bytes;
    use gateway_core::{
        AttemptOutcome, AttemptRecord, ChatChunk, Delta, InjectionMode, LogSource, ProviderKind, RoutingMode,
        StreamAggregate, Usage,
    };
    use uuid::Uuid;

    use super::*;

    fn log() -> GatewayLog {
        GatewayLog {
            id: Uuid::now_v7(),
            created_at: Utc::now(),
            source: LogSource::Api,
            channel_id: Uuid::now_v7(),
            channel_name: Arc::from("support"),
            routing_mode: RoutingMode::Weighted,
            provider_id: Some(Uuid::now_v7()),
            provider_name: Some(Arc::from("openai")),
            provider_kind: Some(ProviderKind::OpenAi),
            model_requested: "gpt-4o".to_owned(),
            model_used: Some("gpt-4o".to_owned()),
            stream: false,
            status_code: 200,
            error_kind: None,
            error_message: None,
            finish_reason: None,
            attempts: vec![AttemptRecord {
                provider_id: Uuid::now_v7(),
                provider: "openai".to_owned(),
                kind: ProviderKind::OpenAi,
                model: "gpt-4o".to_owned(),
                status: Some(200),
                outcome: AttemptOutcome::Success,
                error: None,
                latency_ms: 12,
            }],
            injection_mode: Some(InjectionMode::Prepend),
            injected_prompt: Some(Arc::from("Be brief.")),
            request_preview: Some("hi".to_owned()),
            request_body: Some(Bytes::from_static(br#"{"model":"gpt-4o","messages":[]}"#)),
            upstream_body: None,
            response: ResponseCapture::None,
            ttft_ms: None,
            latency_ms: 42,
            overhead_us: 180,
            usage: Some(Usage::new(3, 4)),
            client_ip: Some("203.0.113.9".parse().unwrap()),
            user_agent: Some("curl/8".to_owned()),
        }
    }

    #[test]
    fn a_json_response_is_stored_verbatim_with_a_preview() {
        let mut event = log();
        let body = br#"{"id":"x","choices":[{"index":0,"message":{"role":"assistant","content":"Hello!"},"finish_reason":"stop"}]}"#;
        event.response = ResponseCapture::Json(Bytes::from_static(body));
        let row = to_row(event, 1024);

        assert_eq!(row.response_body.as_deref().map(str::as_bytes), Some(&body[..]));
        assert_eq!(row.response_preview.as_deref(), Some("Hello!"));
        assert_eq!(row.finish_reason.as_deref(), Some("stop"));
        assert_eq!(row.source, "api");
        assert_eq!(row.routing_mode, "weighted");
        assert_eq!(row.provider_kind.as_deref(), Some("openai"));
        assert_eq!(row.injection_mode.as_deref(), Some("prepend"));
        assert_eq!((row.prompt_tokens, row.completion_tokens, row.total_tokens), (Some(3), Some(4), Some(7)));
        assert_eq!(row.client_ip.as_deref(), Some("203.0.113.9"));
        assert_eq!(row.attempt_count, 1);
        let attempts: Value = serde_json::from_str(&row.attempts).unwrap();
        assert_eq!(attempts[0]["outcome"], "success");
    }

    #[test]
    fn a_stream_is_stored_reassembled() {
        let mut aggregate = StreamAggregate::new(1024);
        for delta in [Delta::role("assistant"), Delta::text("Hel"), Delta::text("lo")] {
            aggregate.observe(&ChatChunk::single("id", "m", 1, delta, None));
        }
        aggregate.observe(&ChatChunk::single("id", "m", 1, Delta::default(), Some("stop".to_owned())));

        let mut event = log();
        event.stream = true;
        event.response = ResponseCapture::Stream(Box::new(aggregate));
        let row = to_row(event, 1024);

        let stored: Value = serde_json::from_str(row.response_body.as_deref().unwrap()).unwrap();
        assert_eq!(stored["choices"][0]["message"]["content"], "Hello");
        assert_eq!(row.response_preview.as_deref(), Some("Hello"));
        assert_eq!(row.finish_reason.as_deref(), Some("stop"));
    }

    #[test]
    fn an_error_body_has_no_preview() {
        let mut event = log();
        event.status_code = 502;
        event.response = ResponseCapture::Json(Bytes::from_static(br#"{"error":{"message":"boom"}}"#));
        let row = to_row(event, 1024);
        assert_eq!(row.response_preview, None);
        assert!(row.response_body.is_some());
    }

    #[test]
    fn oversized_bodies_are_replaced_by_an_envelope() {
        let body = format!(r#"{{"image":"{}"}}"#, "A".repeat(10_000));
        let stored: Value = serde_json::from_str(&json_column(body.as_bytes(), 1024)).unwrap();
        assert_eq!(stored["_truncated"], true);
        assert_eq!(stored["_bytes"], body.len());
        assert_eq!(stored["_preview"].as_str().unwrap().len(), TRUNCATED_PREVIEW_BYTES);
    }

    #[test]
    fn bytes_that_are_not_json_are_kept_as_a_string() {
        for raw in [&b"{not json"[..], b"\xff\xfe", b"", br#"{"lone":"\ud800"}"#] {
            let stored: Value = serde_json::from_str(&json_column(raw, 1024)).unwrap();
            assert_eq!(stored["_invalid_json"], true, "{raw:?}");
            assert!(stored["_raw"].is_string());
        }
    }

    #[test]
    fn nul_escapes_are_replaced_but_escaped_backslashes_are_left_alone() {
        assert_eq!(sanitize_json(r#"{"a":"x\u0000y"}"#), r#"{"a":"x\ufffdy"}"#);
        // `\\u0000` is a literal backslash followed by the text "u0000".
        assert_eq!(sanitize_json(r#"{"a":"x\\u0000y"}"#), r#"{"a":"x\\u0000y"}"#);
        // `\\\u0000` is a literal backslash followed by a real NUL escape.
        assert_eq!(sanitize_json(r#"{"a":"\\\u0000"}"#), r#"{"a":"\\\ufffd"}"#);
        assert_eq!(sanitize_json(r#"{"a":"\n\u0000\u0000é\"\u0041"}"#), r#"{"a":"\n\ufffd\ufffdé\"\u0041"}"#);
        assert!(matches!(sanitize_json(r#"{"a":"plain"}"#), Cow::Borrowed(_)));

        // Whatever comes out must still be JSON with the same shape.
        let stored = json_column(br#"{"text":"a\u0000b","path":"C:\\u0000\\dir"}"#, 1024);
        let value: Value = serde_json::from_str(&stored).unwrap();
        assert_eq!(value["text"], "a\u{fffd}b");
        assert_eq!(value["path"], "C:\\u0000\\dir");
        assert!(!stored.contains("\\u0000\""), "{stored}");
    }

    #[test]
    fn text_columns_lose_nul_bytes_and_are_bounded() {
        assert_eq!(clean_text("a\0b", usize::MAX), "ab");
        assert_eq!(clean_text("héllo wörld", 5), "héllo…");
        let mut event = log();
        event.error_message = Some("x".repeat(10_000));
        event.user_agent = Some("u\0a".to_owned());
        let row = to_row(event, 1024);
        assert_eq!(row.error_message.unwrap().chars().count(), ERROR_MESSAGE_CHARS + 1);
        assert_eq!(row.user_agent.as_deref(), Some("ua"));
    }

    #[test]
    fn a_rejected_row_can_be_stored_without_its_payloads() {
        let mut event = log();
        event.response = ResponseCapture::Json(Bytes::from_static(b"{}"));
        let row = to_row(event, 1024);
        let stripped = without_payloads(&row);
        assert_eq!(stripped.id, row.id);
        assert_eq!(stripped.request_body.as_deref(), Some(r#"{"_unstorable":true}"#));
        assert_eq!(stripped.upstream_body, None, "absent payloads stay absent");
        assert_eq!(stripped.response_body.as_deref(), Some(r#"{"_unstorable":true}"#));
        assert_eq!(stripped.latency_ms, row.latency_ms);
    }

    #[tokio::test]
    async fn a_full_queue_drops_events_instead_of_blocking() {
        let metrics = Arc::new(LiveMetrics::default());
        let (sink, _receiver) = LogSink::channel(2, Arc::clone(&metrics));
        for _ in 0..5 {
            sink.emit(log());
        }
        assert_eq!(sink.depth(), 2);
        assert_eq!(sink.capacity(), 2);
        assert_eq!(metrics.logs_dropped.load(Ordering::Relaxed), 3);
    }
}
