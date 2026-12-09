//! Building the client response and attaching the audit record to it.

use std::borrow::Cow;
use std::sync::Arc;

use axum::body::Body;
use axum::response::Response;
use bytes::Bytes;
use gateway_core::{ChannelRuntime, ChatResponse, ResponseCapture, RouteHealth};
use http::header::{CACHE_CONTROL, CONTENT_TYPE};
use http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use uuid::Uuid;

use super::exchange::{Exchange, LoggedBody};
use super::stream::ClientStream;
use super::upstream::UpstreamStream;
use crate::error::ApiError;
use crate::state::AppState;

pub const REQUEST_ID: HeaderName = HeaderName::from_static("x-request-id");
pub const PROVIDER: HeaderName = HeaderName::from_static("x-aidigest-provider");
pub const MODEL: HeaderName = HeaderName::from_static("x-aidigest-model");
pub const ATTEMPTS: HeaderName = HeaderName::from_static("x-aidigest-attempts");

pub fn request_id_header(id: Uuid) -> Option<HeaderValue> {
    HeaderValue::try_from(id.to_string()).ok()
}

/// Headers that say how the request was served.
fn decorate(headers: &mut HeaderMap, exchange: &Exchange, expose_routing: bool) {
    if let Some(id) = request_id_header(exchange.id()) {
        headers.insert(REQUEST_ID, id);
    }
    if !expose_routing {
        return;
    }
    // Names and model ids are operator-chosen text; one that is not a legal
    // header value is simply not reported.
    if let Some(value) = exchange.log.provider_name.as_deref().and_then(|name| HeaderValue::from_str(name).ok()) {
        headers.insert(PROVIDER, value);
    }
    if let Some(value) = exchange.log.model_used.as_deref().and_then(|model| HeaderValue::from_str(model).ok()) {
        headers.insert(MODEL, value);
    }
    let tried = exchange.log.tried();
    if tried > 0 {
        headers.insert(ATTEMPTS, HeaderValue::from(tried));
    }
}

fn json(state: &AppState, mut exchange: Exchange, status: StatusCode, mut headers: HeaderMap, body: Bytes) -> Response {
    // Shared with the response, not copied.
    exchange.log.response = ResponseCapture::Json(body.clone());
    decorate(&mut headers, &exchange, state.config.expose_routing_headers);

    let mut response = Response::new(Body::new(LoggedBody::new(body, exchange)));
    *response.status_mut() = status;
    *response.headers_mut() = headers;
    response
}

/// An error the gateway is answering with, recorded as the request's outcome.
pub fn error(state: &AppState, mut exchange: Exchange, error: ApiError) -> Response {
    // Codes minted by the gateway are static; an owned one was relayed from a
    // provider that rejected the request.
    let kind = match &error.code {
        Cow::Borrowed(code) => code,
        Cow::Owned(_) => "upstream_rejected",
    };
    exchange.settle_error(error.status.as_u16(), kind, error.message.clone());
    let (status, headers, body) = error.into_parts();
    json(state, exchange, status, headers, body)
}

pub fn completion(state: &AppState, mut exchange: Exchange, completion: &ChatResponse) -> Response {
    let body = match serde_json::to_vec(completion) {
        Ok(body) => Bytes::from(body),
        Err(failure) => {
            tracing::error!(error = %failure, request_id = %exchange.id(), "could not serialise a completion");
            return error(state, exchange, ApiError::internal());
        }
    };
    exchange.log.usage.clone_from(&completion.usage);
    exchange.settle_ok();

    let mut headers = HeaderMap::with_capacity(6);
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    json(state, exchange, StatusCode::OK, headers, body)
}

/// Starts a streamed response. The exchange travels inside the body and is
/// settled by it: on `[DONE]`, on a mid-stream failure, or — if neither
/// happens — as a client disconnect when the body is dropped.
pub fn stream(
    state: &AppState,
    channel: &ChannelRuntime,
    mut exchange: Exchange,
    upstream: UpstreamStream,
    health: Arc<RouteHealth>,
    include_usage: bool,
) -> Response {
    let mut headers = HeaderMap::with_capacity(8);
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("text/event-stream"));
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    // Tells nginx-style proxies not to buffer the stream.
    headers.insert(HeaderName::from_static("x-accel-buffering"), HeaderValue::from_static("no"));
    decorate(&mut headers, &exchange, state.config.expose_routing_headers);

    exchange.begin_stream(state.config.log.max_body_bytes);
    let stream =
        ClientStream::new(upstream, exchange, health, include_usage, state.config.sse_keep_alive, channel.timeout);

    let mut response = Response::new(Body::from_stream(stream.into_stream()));
    *response.headers_mut() = headers;
    response
}
