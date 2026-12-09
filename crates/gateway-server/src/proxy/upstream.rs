//! Talking to a provider: one attempt, start to finish.
//!
//! [`dispatch`] sends a request an adapter built and classifies everything
//! that can come back. Its result is either something the gateway can commit
//! to — a parsed completion, or a stream that has produced its first event —
//! or an [`AttemptFailure`] saying whether another route should be tried.

use std::collections::VecDeque;
use std::time::Duration;

use bytes::{Bytes, BytesMut};
use gateway_core::adapter::{UpstreamError, UpstreamRequest};
use gateway_core::routing::should_failover;
use gateway_core::sse::SseDecoder;
use gateway_core::{
    AdapterError, ChatChunk, ChatResponse, ChunkChoice, Delta, DeltaContent, MessageContent, ProviderAdapter,
    ProviderTarget, StreamEvent, StreamTranslator,
};
use http::header::CONTENT_TYPE;
use tokio::time::{Instant, timeout_at};

/// Largest non-streaming completion the gateway will buffer.
const MAX_RESPONSE_BYTES: usize = 64 * 1024 * 1024;
/// How much of an error response is read; the rest is of no use to anyone.
const MAX_ERROR_BYTES: usize = 64 * 1024;

/// Why an attempt did not produce a response the gateway could commit to.
#[derive(Debug)]
pub struct AttemptFailure {
    /// The upstream HTTP status, if a response arrived at all.
    pub status: Option<u16>,
    /// Full detail, for the audit log and the server log.
    pub detail: String,
    /// What a client may be told: never network details such as addresses.
    pub public: String,
    /// Whether another route should be tried.
    pub retryable: bool,
    pub timed_out: bool,
    /// The provider's own error, when it sent one. Boxed to keep the failure
    /// path's `Result` small.
    pub upstream: Option<Box<UpstreamError>>,
}

impl AttemptFailure {
    fn timeout(budget: Duration, what: &str) -> Self {
        Self {
            status: None,
            detail: format!("timed out after {} ms {what}", budget.as_millis()),
            public: "the provider timed out".to_owned(),
            retryable: true,
            timed_out: true,
            upstream: None,
        }
    }

    fn transport(error: reqwest::Error) -> Self {
        let timed_out = error.is_timeout();
        let public = if timed_out {
            "the provider timed out"
        } else if error.is_connect() {
            "could not connect to the provider"
        } else {
            "the connection to the provider failed"
        };
        Self {
            status: error.status().map(|status| status.as_u16()),
            detail: describe(&error.without_url()),
            public: public.to_owned(),
            retryable: true,
            timed_out,
            upstream: None,
        }
    }

    fn status(status: u16, upstream: UpstreamError) -> Self {
        Self {
            status: Some(status),
            detail: format!("HTTP {status}: {upstream}"),
            public: format!("HTTP {status}: {}", upstream.message),
            // 3xx is a wrong base URL, 1xx nonsense; neither is the client's fault.
            retryable: should_failover(status) || !(400..500).contains(&status),
            timed_out: false,
            upstream: Some(Box::new(upstream)),
        }
    }

    /// A 2xx whose content was unusable.
    fn unusable(status: u16, error: AdapterError) -> Self {
        match error {
            AdapterError::Upstream(upstream) => Self {
                status: Some(status),
                detail: format!("HTTP {status} carrying an error: {upstream}"),
                public: upstream.message.clone(),
                retryable: true,
                timed_out: false,
                upstream: Some(Box::new(upstream)),
            },
            other => Self {
                status: Some(status),
                detail: other.to_string(),
                public: "the provider returned a malformed response".to_owned(),
                retryable: true,
                timed_out: false,
                upstream: None,
            },
        }
    }

    fn stream(status: u16, failure: StreamFailure) -> Self {
        let (detail, public, upstream) = match failure {
            StreamFailure::Upstream(upstream) => {
                (format!("stream reported an error: {upstream}"), upstream.message.clone(), Some(Box::new(upstream)))
            }
            StreamFailure::Transport(detail) => {
                (format!("stream failed: {detail}"), "the connection to the provider failed".to_owned(), None)
            }
            StreamFailure::Protocol(detail) => {
                (format!("stream was malformed: {detail}"), "the provider returned a malformed stream".to_owned(), None)
            }
            StreamFailure::Empty => {
                let text = "the provider closed the stream without sending anything";
                (text.to_owned(), text.to_owned(), None)
            }
        };
        Self { status: Some(status), detail, public, retryable: true, timed_out: false, upstream }
    }
}

/// An error and its causes on one line. `reqwest` in particular keeps the
/// informative part ("connection refused") two levels down.
pub fn describe(error: &(dyn std::error::Error + 'static)) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        let cause_text = cause.to_string();
        if !text.contains(&cause_text) {
            text.push_str(": ");
            text.push_str(&cause_text);
        }
        source = cause.source();
    }
    text
}

pub enum Dispatched {
    Completion(ChatResponse),
    /// A stream that has already yielded its first chunk.
    Stream(UpstreamStream),
}

/// Executes one attempt. `deadline` bounds everything up to the point of
/// commitment: the whole body of a completion, or the first event of a stream.
pub async fn dispatch(
    http: &reqwest::Client,
    adapter: &dyn ProviderAdapter,
    target: &ProviderTarget<'_>,
    request: UpstreamRequest,
    stream: bool,
    budget: Duration,
) -> Result<Dispatched, AttemptFailure> {
    let deadline = Instant::now() + budget;
    let mut response = match timeout_at(deadline, send(http, request)).await {
        Ok(Ok(response)) => response,
        Ok(Err(error)) => return Err(AttemptFailure::transport(error)),
        Err(_) => return Err(AttemptFailure::timeout(budget, "waiting for the provider to respond")),
    };

    let status = response.status().as_u16();
    if !response.status().is_success() {
        // Best effort: whatever arrived in time is what gets parsed.
        let body = timeout_at(deadline, read_body(&mut response, MAX_ERROR_BYTES, true)).await;
        let body = body.ok().and_then(Result::ok).unwrap_or_default();
        return Err(AttemptFailure::status(status, adapter.parse_error(status, &body)));
    }

    if stream && !is_json(&response) {
        let mut upstream = UpstreamStream::live(response, adapter.stream_translator(target));
        return match timeout_at(deadline, upstream.prime()).await {
            Ok(Ok(())) => Ok(Dispatched::Stream(upstream)),
            Ok(Err(failure)) => Err(AttemptFailure::stream(status, failure)),
            Err(_) => Err(AttemptFailure::timeout(budget, "waiting for the first stream event")),
        };
    }

    let body = match timeout_at(deadline, read_body(&mut response, MAX_RESPONSE_BYTES, false)).await {
        Ok(Ok(body)) => body,
        Ok(Err(ReadError::Transport(error))) => return Err(AttemptFailure::transport(error)),
        Ok(Err(ReadError::TooLarge)) => {
            return Err(AttemptFailure::unusable(
                status,
                AdapterError::Decode(format!("response body exceeds {MAX_RESPONSE_BYTES} bytes")),
            ));
        }
        Err(_) => return Err(AttemptFailure::timeout(budget, "reading the provider's response")),
    };
    let completion =
        adapter.parse_chat_response(target, &body).map_err(|error| AttemptFailure::unusable(status, error))?;

    Ok(if stream {
        // The provider ignored `stream: true` and answered in one piece. The
        // client still asked for a stream, so it gets one.
        Dispatched::Stream(UpstreamStream::replay(completion))
    } else {
        Dispatched::Completion(completion)
    })
}

/// Sends a request built by an adapter.
pub async fn send(http: &reqwest::Client, request: UpstreamRequest) -> Result<reqwest::Response, reqwest::Error> {
    let mut builder = http.request(request.method, request.url).headers(request.headers);
    if let Some(body) = request.body {
        builder = builder.body(body);
    }
    builder.send().await
}

fn is_json(response: &reqwest::Response) -> bool {
    response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.trim_start().to_ascii_lowercase().starts_with("application/json"))
}

#[derive(Debug)]
pub enum ReadError {
    Transport(reqwest::Error),
    TooLarge,
}

/// Reads a response body, up to `limit` bytes. With `truncate`, a longer body
/// is cut off rather than refused.
pub async fn read_body(response: &mut reqwest::Response, limit: usize, truncate: bool) -> Result<Bytes, ReadError> {
    let mut first: Option<Bytes> = None;
    let mut rest: Option<BytesMut> = None;
    let mut total = 0_usize;

    while let Some(mut chunk) = response.chunk().await.map_err(ReadError::Transport)? {
        let room = limit - total;
        let overflow = chunk.len() > room;
        if overflow {
            if !truncate {
                return Err(ReadError::TooLarge);
            }
            chunk.truncate(room);
        }
        total += chunk.len();
        match (&mut first, &mut rest) {
            // The common case: the whole body arrived at once, and is passed
            // on without being copied.
            (None, None) => first = Some(chunk),
            (Some(head), None) => {
                let mut buffer = BytesMut::with_capacity(head.len() + chunk.len());
                buffer.extend_from_slice(head);
                buffer.extend_from_slice(&chunk);
                first = None;
                rest = Some(buffer);
            }
            (_, Some(buffer)) => buffer.extend_from_slice(&chunk),
        }
        if overflow {
            break;
        }
    }
    Ok(rest.map(BytesMut::freeze).or(first).unwrap_or_default())
}

// ---------------------------------------------------------------------------
// Streams
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub enum StreamFailure {
    /// The provider reported an error in-band.
    Upstream(UpstreamError),
    Transport(String),
    Protocol(String),
    /// The stream ended, or completed, without a single chunk.
    Empty,
}

/// A provider's streaming response, as canonical events.
pub struct UpstreamStream {
    /// `None` for a replayed completion, and once the body has ended.
    response: Option<reqwest::Response>,
    decoder: SseDecoder,
    translator: Option<Box<dyn StreamTranslator>>,
    ready: VecDeque<StreamEvent>,
    scratch: Vec<StreamEvent>,
    last_activity: Instant,
}

impl UpstreamStream {
    fn live(response: reqwest::Response, translator: Box<dyn StreamTranslator>) -> Self {
        Self {
            response: Some(response),
            decoder: SseDecoder::new(),
            translator: Some(translator),
            ready: VecDeque::new(),
            scratch: Vec::new(),
            last_activity: Instant::now(),
        }
    }

    /// A stream that plays back a completion that arrived whole.
    fn replay(completion: ChatResponse) -> Self {
        Self {
            response: None,
            decoder: SseDecoder::new(),
            translator: None,
            ready: completion_as_events(completion),
            scratch: Vec::new(),
            last_activity: Instant::now(),
        }
    }

    /// When the provider last sent anything, including data that did not
    /// amount to an event (comments, partial lines).
    pub fn last_activity(&self) -> Instant {
        self.last_activity
    }

    /// The next event that has already been received and translated.
    pub fn pop(&mut self) -> Option<StreamEvent> {
        self.ready.pop_front()
    }

    /// Reads from the provider until at least one event is ready. Returns
    /// `false` when the provider has closed the stream and nothing is left.
    ///
    /// Cancel-safe: state only changes after a read has completed, so a caller
    /// may race this against a timer and simply call it again.
    pub async fn fill(&mut self) -> Result<bool, StreamFailure> {
        while self.ready.is_empty() {
            if !self.read_more().await? {
                return Ok(!self.ready.is_empty());
            }
        }
        Ok(true)
    }

    /// One read from the provider, translated. `false` once the body has ended.
    async fn read_more(&mut self) -> Result<bool, StreamFailure> {
        let Some(response) = self.response.as_mut() else { return Ok(false) };

        let open = match response.chunk().await {
            Ok(Some(bytes)) => {
                self.last_activity = Instant::now();
                if let Err(error) = self.decoder.feed(&bytes) {
                    self.response = None;
                    return Err(StreamFailure::Protocol(error.to_string()));
                }
                if let Some(translator) = self.translator.as_mut() {
                    while let Some(event) = self.decoder.next_event() {
                        translator.on_event(&event, &mut self.scratch);
                    }
                }
                true
            }
            Ok(None) => {
                self.response = None;
                if let Some(translator) = self.translator.as_mut() {
                    if let Some(event) = self.decoder.finish() {
                        translator.on_event(&event, &mut self.scratch);
                    }
                    translator.on_end(&mut self.scratch);
                }
                false
            }
            Err(error) => {
                self.response = None;
                return Err(StreamFailure::Transport(describe(&error.without_url())));
            }
        };
        self.ready.extend(self.scratch.drain(..));
        Ok(open)
    }

    /// Waits until the stream has shown what it is going to be: `Ok` once a
    /// chunk is ready to forward, an error if it failed or finished first.
    /// Up to this point nothing has been sent to the client, so a failure
    /// here can still be answered by trying another provider.
    async fn prime(&mut self) -> Result<(), StreamFailure> {
        let mut open = true;
        loop {
            if let Some(verdict) = self.verdict() {
                return verdict;
            }
            if !open {
                return Err(StreamFailure::Empty);
            }
            open = self.read_more().await?;
        }
    }

    fn verdict(&self) -> Option<Result<(), StreamFailure>> {
        self.ready.iter().find_map(|event| match event {
            StreamEvent::Chunk(_) => Some(Ok(())),
            // Says nothing about whether output will follow.
            StreamEvent::Usage(_) => None,
            StreamEvent::Done => Some(Err(StreamFailure::Empty)),
            StreamEvent::Error(error) => Some(Err(StreamFailure::Upstream(error.clone()))),
        })
    }
}

/// Turns a whole completion into the events a stream of it would have produced.
fn completion_as_events(completion: ChatResponse) -> VecDeque<StreamEvent> {
    let ChatResponse { id, created, model, choices, usage, .. } = completion;
    let mut events = VecDeque::with_capacity(choices.len() * 2 + 2);

    for choice in choices {
        let message = choice.message;
        let delta = Delta {
            role: Some(message.role),
            content: message.content.map(|content| match content {
                MessageContent::Text(text) => DeltaContent::Text(text),
                MessageContent::Parts(parts) => {
                    DeltaContent::Other(serde_json::to_value(parts).unwrap_or(serde_json::Value::Null))
                }
            }),
            tool_calls: message.tool_calls.map(|calls| {
                calls
                    .into_iter()
                    .zip(0_u32..)
                    .map(|(mut call, position)| {
                        // Stream deltas address tool calls by index.
                        call.index.get_or_insert(position);
                        call
                    })
                    .collect()
            }),
            extra: message.extra,
        };
        let finish_reason = choice.finish_reason.unwrap_or_else(|| "stop".to_owned());
        for (delta, finish_reason) in [(delta, None), (Delta::default(), Some(finish_reason))] {
            let mut chunk = ChatChunk::single(&id, &model, created, delta, finish_reason);
            if let Some(ChunkChoice { index, .. }) = chunk.choices.first_mut() {
                *index = choice.index;
            }
            events.push_back(StreamEvent::Chunk(chunk));
        }
    }
    if let Some(usage) = usage {
        events.push_back(StreamEvent::Usage(usage));
    }
    events.push_back(StreamEvent::Done);
    events
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_whole_completion_replays_as_a_well_formed_stream() {
        let completion: ChatResponse = serde_json::from_value(json!({
            "id": "chatcmpl-1", "created": 7, "model": "m",
            "choices": [{
                "index": 0,
                "message": {"role": "assistant", "content": "Hello", "tool_calls": [
                    {"id": "call_1", "type": "function", "function": {"name": "f", "arguments": "{}"}}
                ]},
                "finish_reason": "tool_calls"
            }],
            "usage": {"prompt_tokens": 3, "completion_tokens": 2, "total_tokens": 5}
        }))
        .unwrap();

        let events: Vec<StreamEvent> = completion_as_events(completion).into_iter().collect();
        assert_eq!(events.len(), 4);
        let StreamEvent::Chunk(first) = &events[0] else { panic!("expected a chunk") };
        assert_eq!(first.id, "chatcmpl-1");
        assert_eq!(first.choices[0].delta.role.as_deref(), Some("assistant"));
        assert_eq!(first.choices[0].delta.content, Some(DeltaContent::Text("Hello".to_owned())));
        assert_eq!(first.choices[0].delta.tool_calls.as_ref().unwrap()[0].index, Some(0));
        assert_eq!(first.choices[0].finish_reason, None);
        let StreamEvent::Chunk(last) = &events[1] else { panic!("expected a chunk") };
        assert_eq!(last.choices[0].finish_reason.as_deref(), Some("tool_calls"));
        assert!(matches!(&events[2], StreamEvent::Usage(usage) if usage.total_tokens == 5));
        assert_eq!(events[3], StreamEvent::Done);
    }

    #[test]
    fn only_the_listed_statuses_and_non_client_errors_fail_over() {
        let failure = |status| AttemptFailure::status(status, UpstreamError::message("x"));
        for status in [401, 403, 404, 408, 429, 500, 502, 503, 529, 302] {
            assert!(failure(status).retryable, "{status}");
        }
        for status in [400, 409, 413, 422] {
            assert!(!failure(status).retryable, "{status}");
        }
    }

    #[test]
    fn what_clients_are_told_never_includes_transport_detail() {
        let failure = AttemptFailure::stream(200, StreamFailure::Transport("tcp reset by 10.1.2.3:443".to_owned()));
        assert!(failure.detail.contains("10.1.2.3"));
        assert!(!failure.public.contains("10.1.2.3"));
    }

    #[test]
    fn error_chains_are_flattened_without_repeating_themselves() {
        let inner = std::io::Error::other("connection refused");
        let outer = std::io::Error::other(inner);
        // `io::Error::other` displays its payload, so the cause is already in the text.
        assert_eq!(describe(&outer), "connection refused");
    }
}
