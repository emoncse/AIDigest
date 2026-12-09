//! The audit event emitted once per client request.

use std::net::IpAddr;
use std::sync::Arc;

use bytes::Bytes;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::aggregate::StreamAggregate;
use super::{InjectionMode, ProviderKind, RoutingMode, Usage};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogSource {
    /// A client calling `/v1` with a channel key.
    Api,
    /// The admin playground.
    Playground,
}

impl LogSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Api => "api",
            Self::Playground => "playground",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttemptOutcome {
    /// This route served the request.
    Success,
    /// A retryable failure. The gateway moves on to the next route when there
    /// is one; as the last entry of a chain it means the routes ran out.
    Failover,
    /// The provider rejected the request itself (e.g. HTTP 400). Not retried:
    /// another provider would be handed the same bad request.
    Rejected,
    /// The route could not take this request at all: the provider's format
    /// cannot express it, or neither the route nor the request names a model.
    /// Nothing was sent, and nothing is held against the provider.
    Skipped,
}

/// One entry in a request's failover chain.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AttemptRecord {
    pub provider_id: Uuid,
    pub provider: String,
    pub kind: ProviderKind,
    pub model: String,
    /// Upstream HTTP status, when a response was received at all.
    pub status: Option<u16>,
    pub outcome: AttemptOutcome,
    pub error: Option<String>,
    pub latency_ms: u64,
}

/// What the client was sent, in whichever form is cheapest to hand off.
///
/// The request path never serialises anything for the log: a non-streaming
/// body is already bytes (shared, not copied), and a stream is handed over as
/// the aggregate that was being built anyway. The background writer does the
/// encoding.
#[derive(Debug, Default)]
pub enum ResponseCapture {
    #[default]
    None,
    Json(Bytes),
    Stream(Box<StreamAggregate>),
}

/// Everything recorded about one request. Built on the request path out of
/// values that already exist, pushed onto a bounded queue after the response
/// has been handed to the transport, and persisted by a background task.
#[derive(Debug)]
pub struct GatewayLog {
    /// Also the `x-request-id` the client received.
    pub id: Uuid,
    pub created_at: DateTime<Utc>,
    pub source: LogSource,

    pub channel_id: Uuid,
    pub channel_name: Arc<str>,
    pub routing_mode: RoutingMode,

    pub provider_id: Option<Uuid>,
    pub provider_name: Option<Arc<str>>,
    pub provider_kind: Option<ProviderKind>,
    pub model_requested: String,
    pub model_used: Option<String>,

    pub stream: bool,
    /// Effective outcome; 499 when the client disconnected first.
    pub status_code: u16,
    pub error_kind: Option<&'static str>,
    pub error_message: Option<String>,
    pub finish_reason: Option<String>,
    pub attempts: Vec<AttemptRecord>,

    pub injection_mode: Option<InjectionMode>,
    pub injected_prompt: Option<Arc<str>>,

    pub request_preview: Option<String>,
    /// Exactly the bytes the client sent.
    pub request_body: Option<Bytes>,
    /// Exactly the bytes dispatched to the provider on the final attempt.
    pub upstream_body: Option<Bytes>,
    pub response: ResponseCapture,

    pub ttft_ms: Option<u64>,
    pub latency_ms: u64,
    /// Time the gateway itself spent before dispatching upstream: key lookup,
    /// parsing, prompt injection, routing and request translation.
    pub overhead_us: u64,
    pub usage: Option<Usage>,

    pub client_ip: Option<IpAddr>,
    pub user_agent: Option<String>,
}

impl GatewayLog {
    /// A record for a request that has just arrived and has no outcome yet.
    pub fn new(
        id: Uuid,
        created_at: DateTime<Utc>,
        source: LogSource,
        channel_id: Uuid,
        channel_name: Arc<str>,
        routing_mode: RoutingMode,
    ) -> Self {
        Self {
            id,
            created_at,
            source,
            channel_id,
            channel_name,
            routing_mode,
            provider_id: None,
            provider_name: None,
            provider_kind: None,
            model_requested: String::new(),
            model_used: None,
            stream: false,
            status_code: 0,
            error_kind: None,
            error_message: None,
            finish_reason: None,
            attempts: Vec::new(),
            injection_mode: None,
            injected_prompt: None,
            request_preview: None,
            request_body: None,
            upstream_body: None,
            response: ResponseCapture::None,
            ttft_ms: None,
            latency_ms: 0,
            overhead_us: 0,
            usage: None,
            client_ip: None,
            user_agent: None,
        }
    }

    /// Whether this counts against the error rate. Client disconnects (499)
    /// are recorded but are not the gateway's or a provider's failure.
    pub fn is_error(&self) -> bool {
        self.status_code >= 400 && self.status_code != 499
    }

    /// How many routes were actually tried. A skipped route is on record,
    /// but it was never a candidate for this request: being served by the
    /// first route able to take a request is not a failover.
    pub fn tried(&self) -> usize {
        self.attempts.iter().filter(|attempt| attempt.outcome != AttemptOutcome::Skipped).count()
    }

    pub fn failed_over(&self) -> bool {
        self.tried() > 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn log_with(outcomes: &[AttemptOutcome]) -> GatewayLog {
        let mut log = GatewayLog::new(
            Uuid::nil(),
            Utc::now(),
            LogSource::Api,
            Uuid::nil(),
            Arc::from("c"),
            RoutingMode::Sequential,
        );
        log.attempts = outcomes
            .iter()
            .map(|&outcome| AttemptRecord {
                provider_id: Uuid::nil(),
                provider: "p".to_owned(),
                kind: ProviderKind::OpenAi,
                model: "m".to_owned(),
                status: None,
                outcome,
                error: None,
                latency_ms: 0,
            })
            .collect();
        log
    }

    #[test]
    fn skipped_routes_are_recorded_but_not_counted_as_tried() {
        use AttemptOutcome::{Failover, Skipped, Success};

        let served_first_time = log_with(&[Success]);
        assert_eq!(served_first_time.tried(), 1);
        assert!(!served_first_time.failed_over());

        let failed_over = log_with(&[Failover, Success]);
        assert_eq!(failed_over.tried(), 2);
        assert!(failed_over.failed_over());

        // The first route could not take the request; the second served it.
        let passed_over = log_with(&[Skipped, Success]);
        assert_eq!(passed_over.attempts.len(), 2);
        assert_eq!(passed_over.tried(), 1);
        assert!(!passed_over.failed_over());

        assert_eq!(log_with(&[Skipped, Skipped]).tried(), 0);
        assert_eq!(log_with(&[]).tried(), 0);
    }
}
