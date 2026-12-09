//! One client request's audit record, from arrival to emission.
//!
//! An [`Exchange`] is created when a request has been authenticated and is
//! carried along with the response. Whatever happens to that response — it is
//! written out, it fails, the client hangs up half way through a stream — the
//! exchange ends up dropped, and dropping it is what queues the audit event.
//! There is therefore no code path that can forget to log a request.

use std::convert::Infallible;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use bytes::Bytes;
use chrono::Utc;
use gateway_core::{
    AttemptRecord, ChannelRuntime, ChatChunk, GatewayLog, LogSource, ProviderRuntime, ResponseCapture, StreamAggregate,
    Usage,
};
use http_body::{Body, Frame, SizeHint};
use uuid::Uuid;

use crate::logger::LogSink;
use crate::metrics::InFlight;
use crate::net::Client;
use crate::state::AppState;

/// Status recorded when the client went away before the response was complete.
pub const CLIENT_CLOSED: u16 = 499;

pub struct Exchange {
    pub log: GatewayLog,
    aggregate: Option<Box<StreamAggregate>>,
    started: Instant,
    /// Time spent waiting for the client to deliver its request body, which
    /// is the client's network and not the gateway's work.
    body_wait: Duration,
    dispatched: bool,
    settled: bool,
    emitted: bool,
    sink: LogSink,
    _in_flight: InFlight,
}

impl Exchange {
    pub fn begin(
        state: &AppState,
        channel: &ChannelRuntime,
        source: LogSource,
        started: Instant,
        client: Client,
        user_agent: Option<String>,
    ) -> Self {
        let mut log =
            GatewayLog::new(Uuid::now_v7(), Utc::now(), source, channel.id, channel.name.clone(), channel.routing_mode);
        log.client_ip = client.ip;
        log.user_agent = user_agent;
        Self {
            log,
            aggregate: None,
            started,
            body_wait: Duration::ZERO,
            dispatched: false,
            settled: false,
            emitted: false,
            sink: state.logs.clone(),
            _in_flight: state.metrics.begin_request(),
        }
    }

    pub fn id(&self) -> Uuid {
        self.log.id
    }

    pub fn started(&self) -> Instant {
        self.started
    }

    pub fn add_body_wait(&mut self, waited: Duration) {
        self.body_wait += waited;
    }

    /// Call immediately before the first upstream dispatch. Everything up to
    /// this point, minus the wait for the request body, is the gateway's own
    /// overhead.
    pub fn mark_dispatch(&mut self) {
        if !self.dispatched {
            self.dispatched = true;
            let overhead = self.started.elapsed().saturating_sub(self.body_wait);
            self.log.overhead_us = u64::try_from(overhead.as_micros()).unwrap_or(u64::MAX);
        }
    }

    pub fn record_attempt(&mut self, attempt: AttemptRecord) {
        self.log.attempts.push(attempt);
    }

    /// Records which provider produced the outcome that is about to be sent.
    pub fn set_provider(&mut self, provider: &ProviderRuntime, model: &str) {
        self.log.provider_id = Some(provider.id);
        self.log.provider_name = Some(provider.name.clone());
        self.log.provider_kind = Some(provider.kind);
        self.log.model_used = Some(model.to_owned());
    }

    pub fn settle_ok(&mut self) {
        self.settled = true;
        self.log.status_code = 200;
    }

    pub fn settle_error(&mut self, status: u16, kind: &'static str, message: impl Into<String>) {
        self.settled = true;
        self.log.status_code = status;
        self.log.error_kind = Some(kind);
        self.log.error_message = Some(message.into());
    }

    /// The response was fully prepared but the client was gone before it
    /// could be written. An error outcome stays as it is; a success did not
    /// reach anybody and is recorded as a disconnect.
    pub fn mark_undelivered(&mut self) {
        if self.log.status_code < 400 {
            self.settled = false;
        }
    }

    // --- streaming -------------------------------------------------------

    pub fn begin_stream(&mut self, max_text_bytes: usize) {
        self.aggregate = Some(Box::new(StreamAggregate::new(max_text_bytes)));
    }

    /// Folds a chunk that is about to be sent into the reassembled response,
    /// and stamps time-to-first-token when it is the first to carry output.
    pub fn observe_chunk(&mut self, chunk: &ChatChunk) {
        let Some(aggregate) = self.aggregate.as_mut() else { return };
        if aggregate.observe(chunk) && self.log.ttft_ms.is_none() {
            self.log.ttft_ms = Some(elapsed_ms(self.started));
        }
    }

    pub fn set_stream_usage(&mut self, usage: Usage) {
        if let Some(aggregate) = self.aggregate.as_mut() {
            aggregate.set_usage(usage);
        }
    }

    /// The trailing `choices: []` chunk that reports usage to clients which
    /// asked for it, carrying the same identity as the chunks before it.
    pub fn usage_chunk(&self, usage: Usage) -> Option<ChatChunk> {
        let aggregate = self.aggregate.as_ref()?;
        Some(ChatChunk::usage_only(aggregate.id(), aggregate.model(), aggregate.created(), usage))
    }

    // --- emission --------------------------------------------------------

    /// Queues the audit event. Explicit spelling of "drop it now".
    pub fn complete(mut self) {
        self.emit();
    }

    fn emit(&mut self) {
        if self.emitted {
            return;
        }
        self.emitted = true;

        // The record is moved out; what is left behind is never read again.
        let placeholder = GatewayLog::new(
            self.log.id,
            self.log.created_at,
            self.log.source,
            self.log.channel_id,
            self.log.channel_name.clone(),
            self.log.routing_mode,
        );
        let mut log = std::mem::replace(&mut self.log, placeholder);

        log.latency_ms = elapsed_ms(self.started);
        if !self.settled {
            log.status_code = CLIENT_CLOSED;
            log.error_kind = Some("client_closed");
            log.error_message = Some("The client disconnected before the response was complete.".to_owned());
        }
        if let Some(aggregate) = self.aggregate.take() {
            if log.usage.is_none() {
                log.usage = aggregate.usage().cloned();
            }
            // Whatever was streamed before a failure is still what the client saw.
            if aggregate.chunk_count() > 0 {
                log.response = ResponseCapture::Stream(aggregate);
            }
        }
        self.sink.emit(log);
    }
}

impl Drop for Exchange {
    fn drop(&mut self) {
        self.emit();
    }
}

fn elapsed_ms(since: Instant) -> u64 {
    u64::try_from(since.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// A complete response body that reports when it has been handed over.
///
/// The audit event must not be queued before the client's bytes are on their
/// way, and must not be lost if they never get there. This body yields its
/// one data frame and emits the event the moment the transport has taken that
/// frame and lets go of the body; if the body is dropped with the frame still
/// inside, the client had already gone and the exchange is marked accordingly.
pub struct LoggedBody {
    data: Option<Bytes>,
    length: u64,
    exchange: Option<Exchange>,
}

impl LoggedBody {
    pub fn new(data: Bytes, exchange: Exchange) -> Self {
        Self { length: data.len() as u64, data: Some(data), exchange: Some(exchange) }
    }
}

impl Body for LoggedBody {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        _context: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        if let Some(data) = self.data.take() {
            return Poll::Ready(Some(Ok(Frame::data(data))));
        }
        // The transport came back for more: everything has been handed over.
        if let Some(exchange) = self.exchange.take() {
            exchange.complete();
        }
        Poll::Ready(None)
    }

    fn is_end_stream(&self) -> bool {
        self.data.is_none()
    }

    fn size_hint(&self) -> SizeHint {
        SizeHint::with_exact(if self.data.is_some() { self.length } else { 0 })
    }
}

impl Drop for LoggedBody {
    fn drop(&mut self) {
        if let Some(mut exchange) = self.exchange.take() {
            if self.data.is_some() {
                exchange.mark_undelivered();
            }
            exchange.complete();
        }
    }
}
