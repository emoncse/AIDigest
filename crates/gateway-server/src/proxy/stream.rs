//! The client side of a streamed completion.
//!
//! The response body *is* the translation loop: each time the transport asks
//! for the next frame, the loop reads from the provider, translates, and hands
//! back the bytes. There is no relay task and no channel between the two
//! sockets, so a token costs one wake-up on its way through, the provider is
//! read only as fast as the client accepts data, and a client that goes away
//! tears the upstream request down simply by dropping this body.

use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use bytes::{BufMut, Bytes, BytesMut};
use futures_util::Stream;
use gateway_core::routing::monotonic_ms;
use gateway_core::{RouteHealth, StreamEvent};
use serde::Serialize;

use super::exchange::Exchange;
use super::upstream::{StreamFailure, UpstreamStream};
use crate::error::ApiError;

const DONE_FRAME: &[u8] = b"data: [DONE]\n\n";
/// An SSE comment: ignored by every client, but enough traffic to stop a
/// proxy's idle timer from cutting a slow answer short.
const KEEP_ALIVE_FRAME: &[u8] = b": keep-alive\n\n";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Open,
    /// The final frame has been produced but not yet taken by the transport.
    Finished,
    Closed,
}

pub struct ClientStream {
    upstream: UpstreamStream,
    exchange: Option<Exchange>,
    health: Arc<RouteHealth>,
    /// Whether the client asked for the trailing usage chunk.
    include_usage: bool,
    keep_alive: Duration,
    /// Longest silence tolerated from the provider mid-stream.
    idle_timeout: Duration,
    phase: Phase,
}

impl ClientStream {
    pub fn new(
        upstream: UpstreamStream,
        exchange: Exchange,
        health: Arc<RouteHealth>,
        include_usage: bool,
        keep_alive: Duration,
        idle_timeout: Duration,
    ) -> Self {
        Self { upstream, exchange: Some(exchange), health, include_usage, keep_alive, idle_timeout, phase: Phase::Open }
    }

    pub fn into_stream(self) -> impl Stream<Item = Result<Bytes, Infallible>> + Send + 'static {
        futures_util::stream::unfold(self, |mut stream| async move {
            let frame = stream.next_frame().await?;
            Some((Ok(frame), stream))
        })
    }

    async fn next_frame(&mut self) -> Option<Bytes> {
        match self.phase {
            Phase::Open => {}
            Phase::Finished => {
                // The transport has taken the last frame and come back for
                // more, so the client's copy is on its way: now the audit
                // event may be queued.
                self.phase = Phase::Closed;
                if let Some(exchange) = self.exchange.take() {
                    exchange.complete();
                }
                return None;
            }
            Phase::Closed => return None,
        }

        loop {
            // Everything the provider has already delivered goes out as one
            // frame: one write instead of one per token when tokens arrive in
            // bursts.
            let mut out = BytesMut::new();
            while self.phase == Phase::Open
                && let Some(event) = self.upstream.pop()
            {
                self.encode(event, &mut out);
            }
            if !out.is_empty() {
                return Some(out.freeze());
            }

            let silence = self.upstream.last_activity().elapsed();
            let wait = self.keep_alive.min(self.idle_timeout.saturating_sub(silence));
            match tokio::time::timeout(wait, self.upstream.fill()).await {
                Ok(Ok(true)) => {}
                Ok(Ok(false)) => {
                    let message = "the provider closed the stream before the response was complete";
                    self.fail(&mut out, 502, "stream_truncated", message, message.to_owned());
                    return Some(out.freeze());
                }
                Ok(Err(failure)) => {
                    let (public, detail) = match failure {
                        StreamFailure::Upstream(error) => (error.message.clone(), error.to_string()),
                        StreamFailure::Transport(detail) => {
                            ("the connection to the provider failed".to_owned(), detail)
                        }
                        StreamFailure::Protocol(detail) => ("the provider sent a malformed stream".to_owned(), detail),
                        StreamFailure::Empty => {
                            let text = "the provider closed the stream".to_owned();
                            (text.clone(), text)
                        }
                    };
                    self.fail(&mut out, 502, "upstream_stream_error", &public, detail);
                    return Some(out.freeze());
                }
                Err(_) if self.upstream.last_activity().elapsed() >= self.idle_timeout => {
                    let message = format!("the provider sent nothing for {} ms", self.idle_timeout.as_millis());
                    self.fail(&mut out, 504, "upstream_idle_timeout", &message, message.clone());
                    return Some(out.freeze());
                }
                Err(_) => return Some(Bytes::from_static(KEEP_ALIVE_FRAME)),
            }
        }
    }

    fn encode(&mut self, event: StreamEvent, out: &mut BytesMut) {
        match event {
            StreamEvent::Chunk(chunk) => {
                if let Some(exchange) = self.exchange.as_mut() {
                    exchange.observe_chunk(&chunk);
                }
                write_data(out, &chunk);
            }
            StreamEvent::Usage(usage) => {
                let Some(exchange) = self.exchange.as_mut() else { return };
                // Always recorded; only forwarded to clients that asked.
                if self.include_usage
                    && let Some(chunk) = exchange.usage_chunk(usage.clone())
                {
                    write_data(out, &chunk);
                }
                exchange.set_stream_usage(usage);
            }
            StreamEvent::Done => {
                out.extend_from_slice(DONE_FRAME);
                if let Some(exchange) = self.exchange.as_mut() {
                    exchange.settle_ok();
                }
                self.phase = Phase::Finished;
            }
            StreamEvent::Error(error) => {
                let detail = error.to_string();
                self.fail(out, 502, "upstream_stream_error", &error.message, detail);
            }
        }
    }

    /// Ends the stream with an error. The status line was sent long ago, so
    /// the failure travels in-band, in the shape OpenAI's SDKs raise on, and
    /// the stream ends *without* `[DONE]` so that no client can mistake a
    /// partial answer for a complete one.
    fn fail(&mut self, out: &mut BytesMut, status: u16, kind: &'static str, public: &str, detail: String) {
        let request_id = self.exchange.as_ref().map(Exchange::id);
        tracing::warn!(request_id = ?request_id, kind, error = %detail, "stream failed after the response had started");

        let error = ApiError::new(
            http::StatusCode::from_u16(status).unwrap_or(http::StatusCode::BAD_GATEWAY),
            "upstream_error",
            kind,
            public,
        );
        out.extend_from_slice(b"data: ");
        out.extend_from_slice(&error.body_bytes());
        out.extend_from_slice(b"\n\n");

        self.health.record_failure(monotonic_ms());
        if let Some(exchange) = self.exchange.as_mut() {
            exchange.settle_error(status, kind, detail);
        }
        self.phase = Phase::Finished;
    }
}

/// Appends `data: <json>\n\n`. Nothing is appended if serialisation fails,
/// which a chunk made of strings and numbers cannot actually do.
fn write_data(out: &mut BytesMut, value: &impl Serialize) {
    let mark = out.len();
    out.extend_from_slice(b"data: ");
    if let Err(error) = serde_json::to_writer((&mut *out).writer(), value) {
        tracing::error!(%error, "could not serialise a stream chunk");
        out.truncate(mark);
        return;
    }
    out.extend_from_slice(b"\n\n");
}

#[cfg(test)]
mod tests {
    use gateway_core::{ChatChunk, Delta};

    use super::*;

    #[test]
    fn chunks_are_framed_as_server_sent_events() {
        let mut out = BytesMut::new();
        write_data(&mut out, &ChatChunk::single("id-1", "m", 5, Delta::text("hi"), None));
        let text = std::str::from_utf8(&out).unwrap();
        assert!(text.starts_with("data: {"));
        assert!(text.ends_with("}\n\n"));
        assert_eq!(text.matches('\n').count(), 2, "one event, no stray line breaks");

        let chunk: ChatChunk = serde_json::from_str(text.trim_start_matches("data: ").trim()).unwrap();
        assert_eq!(chunk.id, "id-1");
    }
}
