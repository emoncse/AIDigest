//! Routing one request: walk the channel's plan until a provider serves it.

use std::sync::Arc;
use std::time::Instant;

use axum::response::Response;
use gateway_core::adapter::{UpstreamError, adapter_for};
use gateway_core::routing::monotonic_ms;
use gateway_core::{
    AdapterError, AttemptOutcome, AttemptRecord, ChannelRuntime, ChatRequest, ProviderTarget, RouteTarget,
};
use http::StatusCode;

use super::exchange::Exchange;
use super::respond;
use super::upstream::{self, AttemptFailure, Dispatched};
use crate::error::ApiError;
use crate::state::AppState;

/// What went wrong across the attempts that did not serve the request.
#[derive(Default)]
struct Tally {
    /// Attempts that reached, or tried to reach, a provider.
    failed: usize,
    rate_limited: usize,
    last: Option<(Arc<str>, AttemptFailure)>,
    /// A route had no model to send.
    missing_model: bool,
    /// Why a provider's format could not express the request.
    unsupported: Option<String>,
}

fn attempt(
    route: &RouteTarget,
    model: &str,
    started: Instant,
    status: Option<u16>,
    outcome: AttemptOutcome,
    error: Option<String>,
) -> AttemptRecord {
    AttemptRecord {
        provider_id: route.provider.id,
        provider: route.provider.name.to_string(),
        kind: route.provider.kind,
        model: model.to_owned(),
        status,
        outcome,
        error,
        latency_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
    }
}

/// Serves `request` — already validated, with the channel prompt applied —
/// from the first route in the channel's plan that can.
pub async fn execute(
    state: &AppState,
    channel: &ChannelRuntime,
    mut exchange: Exchange,
    request: ChatRequest,
) -> Response {
    let stream = request.wants_stream();
    let routes = channel.router.routes();
    let plan = channel.router.plan(monotonic_ms());
    if plan.is_empty() {
        let error = ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "server_error",
            "no_routes",
            "This channel has no enabled provider to route to.",
        );
        return respond::error(state, exchange, error);
    }

    let mut tally = Tally::default();
    for route in plan.into_iter().filter_map(|index| routes.get(index)) {
        let provider = &route.provider;
        let model = route.upstream_model(&request.model);
        let started = Instant::now();

        if model.is_empty() {
            tally.missing_model = true;
            let reason = "the route pins no model and the request names none";
            exchange.record_attempt(attempt(route, model, started, None, AttemptOutcome::Skipped, Some(reason.into())));
            continue;
        }

        let target = ProviderTarget {
            kind: provider.kind,
            base_url: &provider.base_url,
            api_key: provider.api_key.expose(),
            model,
        };
        let adapter = adapter_for(provider.kind);
        let upstream_request = match adapter.chat_request(&target, &request, stream) {
            Ok(upstream_request) => upstream_request,
            Err(AdapterError::Unsupported { reason, .. }) => {
                // Not this provider's failure: its format cannot carry the
                // request. Another route may be able to.
                let record = attempt(route, model, started, None, AttemptOutcome::Skipped, Some(reason.clone()));
                exchange.record_attempt(record);
                tally.unsupported = Some(reason);
                continue;
            }
            Err(error) => {
                // A broken credential or an encoding failure: this route
                // cannot work until someone fixes it.
                let detail = error.to_string();
                tracing::warn!(request_id = %exchange.id(), provider = %provider.name, error = %detail, "route is unusable");
                route.health.record_failure(monotonic_ms());
                exchange.record_attempt(attempt(
                    route,
                    model,
                    started,
                    None,
                    AttemptOutcome::Failover,
                    Some(detail.clone()),
                ));
                tally.failed += 1;
                tally.last = Some((
                    provider.name.clone(),
                    AttemptFailure {
                        status: None,
                        detail,
                        public: "the provider is misconfigured".to_owned(),
                        retryable: true,
                        timed_out: false,
                        upstream: None,
                    },
                ));
                continue;
            }
        };

        exchange.mark_dispatch();
        exchange.log.upstream_body.clone_from(&upstream_request.body);

        match upstream::dispatch(&state.http, adapter, &target, upstream_request, stream, channel.timeout).await {
            Ok(dispatched) => {
                route.health.record_success();
                exchange.record_attempt(attempt(route, model, started, Some(200), AttemptOutcome::Success, None));
                exchange.set_provider(provider, model);
                return match dispatched {
                    Dispatched::Completion(completion) => respond::completion(state, exchange, &completion),
                    Dispatched::Stream(upstream) => respond::stream(
                        state,
                        channel,
                        exchange,
                        upstream,
                        Arc::clone(&route.health),
                        request.wants_stream_usage(),
                    ),
                };
            }
            Err(failure) if failure.retryable => {
                tracing::warn!(
                    request_id = %exchange.id(),
                    channel = %channel.name,
                    provider = %provider.name,
                    model,
                    status = ?failure.status,
                    error = %failure.detail,
                    "provider attempt failed; trying the next route"
                );
                route.health.record_failure(monotonic_ms());
                let record = attempt(
                    route,
                    model,
                    started,
                    failure.status,
                    AttemptOutcome::Failover,
                    Some(failure.detail.clone()),
                );
                exchange.record_attempt(record);
                tally.failed += 1;
                tally.rate_limited += usize::from(failure.status == Some(429));
                tally.last = Some((provider.name.clone(), failure));
            }
            Err(failure) => {
                // The provider is healthy and said no to this particular
                // request. Every other provider would be handed the same
                // request, so the answer goes back to the client as it is.
                route.health.record_success();
                let record = attempt(
                    route,
                    model,
                    started,
                    failure.status,
                    AttemptOutcome::Rejected,
                    Some(failure.detail.clone()),
                );
                exchange.record_attempt(record);
                exchange.set_provider(provider, model);
                return respond::error(state, exchange, rejected(failure));
            }
        }
    }

    let error = exhausted(tally, state.config.expose_routing_headers);
    tracing::warn!(request_id = %exchange.id(), channel = %channel.name, error = %error.message, "request could not be served");
    respond::error(state, exchange, error)
}

/// Relays a provider's refusal: its status, its message, its error code.
fn rejected(failure: AttemptFailure) -> ApiError {
    let status = failure.status.and_then(|status| StatusCode::from_u16(status).ok()).unwrap_or(StatusCode::BAD_REQUEST);
    match failure.upstream.map(|upstream| *upstream) {
        Some(UpstreamError { message, code: Some(code), .. }) => {
            ApiError::new(status, "invalid_request_error", code, message)
        }
        Some(UpstreamError { message, .. }) => {
            ApiError::new(status, "invalid_request_error", "upstream_rejected", message)
        }
        None => ApiError::new(status, "invalid_request_error", "upstream_rejected", failure.public),
    }
}

/// The answer when every route in the plan has been tried.
fn exhausted(tally: Tally, name_providers: bool) -> ApiError {
    let Some((provider, last)) = tally.last else {
        // Nothing was ever sent upstream.
        return match tally.unsupported {
            Some(reason) => ApiError::bad_request(
                "unsupported_request",
                format!("No provider on this channel can serve this request: {reason}"),
            ),
            None if tally.missing_model => ApiError::bad_request(
                "model_required",
                "The request does not name a model and this channel's routes do not pin one.",
            ),
            None => ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "server_error",
                "no_routes",
                "This channel has no usable provider route.",
            ),
        };
    };

    let source = if name_providers { format!(" from {provider}") } else { String::new() };
    let attempts = match tally.failed {
        1 => "The provider attempt failed".to_owned(),
        count => format!("All {count} provider attempts failed"),
    };

    if tally.rate_limited == tally.failed {
        return ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "rate_limit_error",
            "upstream_rate_limited",
            format!("Every provider on this channel is rate limited. Last error{source}: {}", last.public),
        );
    }
    if last.timed_out {
        return ApiError::new(
            StatusCode::GATEWAY_TIMEOUT,
            "server_error",
            "upstream_timeout",
            format!("{attempts}; the last one{source} timed out."),
        );
    }
    ApiError::new(
        StatusCode::BAD_GATEWAY,
        "server_error",
        "all_providers_failed",
        format!("{attempts}. Last error{source}: {}", last.public),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failure(status: Option<u16>, timed_out: bool) -> AttemptFailure {
        AttemptFailure {
            status,
            detail: "detail with 10.0.0.8".to_owned(),
            public: "the provider said no".to_owned(),
            retryable: true,
            timed_out,
            upstream: None,
        }
    }

    fn tally(failed: usize, rate_limited: usize, last: AttemptFailure) -> Tally {
        Tally { failed, rate_limited, last: Some((Arc::from("Acme AI"), last)), ..Tally::default() }
    }

    #[test]
    fn rate_limits_everywhere_stay_a_rate_limit() {
        let error = exhausted(tally(2, 2, failure(Some(429), false)), true);
        assert_eq!(error.status, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(error.code, "upstream_rate_limited");
    }

    #[test]
    fn a_final_timeout_is_a_gateway_timeout() {
        let error = exhausted(tally(2, 1, failure(None, true)), true);
        assert_eq!(error.status, StatusCode::GATEWAY_TIMEOUT);
        assert!(error.message.contains("from Acme AI"));
    }

    #[test]
    fn mixed_failures_are_a_bad_gateway_that_names_no_internals() {
        let error = exhausted(tally(3, 1, failure(Some(503), false)), false);
        assert_eq!(error.status, StatusCode::BAD_GATEWAY);
        assert_eq!(error.message, "All 3 provider attempts failed. Last error: the provider said no");
        assert!(!error.message.contains("Acme"), "provider names are hidden when routing headers are");
        assert!(!error.message.contains("10.0.0.8"));
    }

    #[test]
    fn requests_no_route_could_even_attempt_are_the_callers_to_fix() {
        let unsupported = Tally { unsupported: Some("audio input".to_owned()), ..Tally::default() };
        let error = exhausted(unsupported, true);
        assert_eq!(error.status, StatusCode::BAD_REQUEST);
        assert_eq!(error.code, "unsupported_request");
        assert!(error.message.contains("audio input"));

        let error = exhausted(Tally { missing_model: true, ..Tally::default() }, true);
        assert_eq!(error.code, "model_required");
    }

    #[test]
    fn a_rejection_is_relayed_with_the_providers_own_status_and_code() {
        let mut refused = failure(Some(422), false);
        refused.upstream = Some(Box::new(UpstreamError {
            message: "max_tokens is too large".to_owned(),
            kind: Some("invalid_request_error".to_owned()),
            code: Some("context_length_exceeded".to_owned()),
        }));
        let error = rejected(refused);
        assert_eq!(error.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(error.code, "context_length_exceeded");
        assert_eq!(error.message, "max_tokens is too large");
    }
}
