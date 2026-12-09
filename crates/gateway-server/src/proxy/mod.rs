//! The OpenAI-compatible surface: `POST /v1/chat/completions` and
//! `GET /v1/models`, authenticated with a channel key.

pub mod exchange;
pub mod pipeline;
pub mod respond;
pub mod stream;
pub mod upstream;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use bytes::Bytes;
use gateway_core::adapter::truncate;
use gateway_core::inject::apply_system_prompt;
use gateway_core::{ChannelRuntime, ChatRequest, LogSource};
use http::header::{AUTHORIZATION, CONTENT_LENGTH, CONTENT_TYPE};
use http::request::Parts;
use http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use http_body_util::{BodyExt, LengthLimitError, Limited};
use serde_json::json;
use tower_http::cors::{AllowHeaders, AllowOrigin, CorsLayer};
use tracing::Instrument;
use uuid::Uuid;

use self::exchange::Exchange;
use crate::config::CorsOrigins;
use crate::error::ApiError;
use crate::net::{Client, header_text};
use crate::state::AppState;

const API_KEY: HeaderName = HeaderName::from_static("x-api-key");
/// No real key is anywhere near this long; anything longer is not hashed.
const MAX_KEY_LEN: usize = 512;
/// How long a client may take to deliver its request body.
const REQUEST_BODY_TIMEOUT: Duration = Duration::from_secs(120);
const PREVIEW_CHARS: usize = 300;

pub fn router(state: &AppState) -> Router<AppState> {
    let router =
        Router::new().route("/v1/chat/completions", post(chat_completions)).route("/v1/models", get(list_models));
    match cors(&state.config.cors) {
        Some(layer) => router.layer(layer),
        None => router,
    }
}

/// Browsers may call `/v1` only from origins the operator listed. Without a
/// list there are no CORS headers at all, which is what a server-to-server
/// API wants.
fn cors(origins: &CorsOrigins) -> Option<CorsLayer> {
    let allow_origin = match origins {
        CorsOrigins::None => return None,
        CorsOrigins::Any => AllowOrigin::any(),
        CorsOrigins::List(origins) => {
            AllowOrigin::list(origins.iter().filter_map(|origin| HeaderValue::from_str(origin).ok()))
        }
    };
    Some(
        CorsLayer::new()
            .allow_origin(allow_origin)
            .allow_methods([Method::GET, Method::POST, Method::OPTIONS])
            // SDKs add headers of their own (`x-stainless-*`); the key header
            // is the only one that matters, and it is checked on every call.
            .allow_headers(AllowHeaders::mirror_request())
            .expose_headers([respond::REQUEST_ID, respond::PROVIDER, respond::MODEL, respond::ATTEMPTS])
            .max_age(Duration::from_secs(3600)),
    )
}

// ---------------------------------------------------------------------------
// Authentication
// ---------------------------------------------------------------------------

/// The channel key as presented: `x-api-key`, or `Authorization: Bearer` for
/// OpenAI SDKs, which have no way to send anything else.
fn presented_key(headers: &HeaderMap) -> Option<&str> {
    if let Some(key) = header_text(headers, API_KEY.as_str()) {
        return Some(key);
    }
    let (scheme, key) = headers.get(AUTHORIZATION)?.to_str().ok()?.split_once(' ')?;
    scheme.eq_ignore_ascii_case("bearer").then(|| key.trim()).filter(|key| !key.is_empty())
}

/// Why a presented key did not open a channel.
enum Refusal {
    /// No key, or one that no channel has. There is no channel to file an
    /// audit record under, so these are only counted.
    Unknown(ApiError),
    /// The right key for a channel that is switched off.
    Disabled(Arc<ChannelRuntime>),
}

impl Refusal {
    fn into_error(self) -> ApiError {
        match self {
            Self::Unknown(error) => error,
            Self::Disabled(_) => channel_disabled(),
        }
    }
}

fn channel_disabled() -> ApiError {
    ApiError::forbidden("channel_disabled", "This channel is disabled.")
}

fn authenticate(state: &AppState, headers: &HeaderMap) -> Result<Arc<ChannelRuntime>, Refusal> {
    let unknown = || Refusal::Unknown(ApiError::unauthorized("invalid_api_key", "Unknown API key."));
    let outcome = match presented_key(headers) {
        None => Err(Refusal::Unknown(ApiError::unauthorized(
            "missing_api_key",
            "No API key was provided. Send the channel key in the `x-api-key` header or as `Authorization: Bearer`.",
        ))),
        Some(key) if key.len() > MAX_KEY_LEN => Err(unknown()),
        // One hash and one map lookup against the in-memory snapshot.
        Some(key) => match state.cache.channel_for_key(key) {
            None => Err(unknown()),
            Some(channel) if !channel.enabled => Err(Refusal::Disabled(channel)),
            Some(channel) => Ok(channel),
        },
    };
    if outcome.is_err() {
        state.metrics.auth_failures.fetch_add(1, Ordering::Relaxed);
    }
    outcome
}

/// A refusal issued before the request was tied to a channel. It still gets a
/// request id, but there is no channel to file an audit record under.
fn refuse(error: ApiError) -> Response {
    let mut response = error.into_response();
    if let Some(id) = respond::request_id_header(Uuid::now_v7()) {
        response.headers_mut().insert(respond::REQUEST_ID, id);
    }
    response
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

async fn chat_completions(State(state): State<AppState>, request: Request) -> Response {
    let started = Instant::now();
    let (parts, body) = request.into_parts();
    match authenticate(&state, &parts.headers) {
        Ok(channel) => serve_chat(&state, &channel, LogSource::Api, started, &parts, body).await,
        // Nothing is read or routed, but the refusal goes on the channel's
        // record: whoever switched it off can see what is still calling it.
        Err(Refusal::Disabled(channel)) => {
            let exchange = begin(&state, &channel, LogSource::Api, started, &parts);
            respond::error(&state, exchange, channel_disabled())
        }
        Err(Refusal::Unknown(error)) => refuse(error),
    }
}

fn begin(state: &AppState, channel: &ChannelRuntime, source: LogSource, started: Instant, parts: &Parts) -> Exchange {
    let client = Client::of(parts, state.config.trust_proxy_headers);
    let user_agent = header_text(&parts.headers, "user-agent").map(str::to_owned);
    Exchange::begin(state, channel, source, started, client, user_agent)
}

/// Serves one chat completion on `channel`. Shared by the public endpoint and
/// the admin playground, which differ only in how the channel was chosen.
pub async fn serve_chat(
    state: &AppState,
    channel: &ChannelRuntime,
    source: LogSource,
    started: Instant,
    parts: &Parts,
    body: Body,
) -> Response {
    let mut exchange = begin(state, channel, source, started, parts);

    let waiting = Instant::now();
    let received = read_body(&parts.headers, body, state.config.max_request_body_bytes).await;
    exchange.add_body_wait(waiting.elapsed());
    let bytes = match received {
        Ok(bytes) => bytes,
        Err(error) => return respond::error(state, exchange, error),
    };
    // Shared, not copied: the audit record keeps exactly what was sent.
    exchange.log.request_body = Some(bytes.clone());

    let mut request: ChatRequest = match serde_json::from_slice(&bytes) {
        Ok(request) => request,
        Err(error) => {
            let message = format!("The request body is not a valid chat completion request: {error}");
            return respond::error(state, exchange, ApiError::bad_request("invalid_request", message));
        }
    };
    exchange.log.model_requested.clone_from(&request.model);
    exchange.log.stream = request.wants_stream();
    if request.messages.is_empty() {
        let error = ApiError::bad_request("invalid_request", "`messages` must contain at least one message.");
        return respond::error(state, exchange, error);
    }
    exchange.log.request_preview = request.last_user_text().map(|text| truncate(&text, PREVIEW_CHARS));

    // The channel's system prompt is applied once, to the canonical request,
    // so every provider in the failover chain sees the same conversation.
    if let Some(prompt) = &channel.system_prompt
        && apply_system_prompt(&mut request.messages, prompt, channel.injection_mode)
    {
        exchange.log.injection_mode = Some(channel.injection_mode);
        exchange.log.injected_prompt = Some(Arc::clone(prompt));
    }

    let span = tracing::debug_span!("chat", request_id = %exchange.id(), channel = %channel.name);
    pipeline::execute(state, channel, exchange, request).instrument(span).await
}

async fn read_body(headers: &HeaderMap, body: Body, limit: usize) -> Result<Bytes, ApiError> {
    let too_large = || {
        ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "invalid_request_error",
            "payload_too_large",
            format!("The request body exceeds the {limit}-byte limit."),
        )
    };
    // Refuse an oversized upload before reading any of it.
    let declared = header_text(headers, CONTENT_LENGTH.as_str()).and_then(|length| length.parse::<u64>().ok());
    if declared.is_some_and(|length| length > limit as u64) {
        return Err(too_large());
    }

    match tokio::time::timeout(REQUEST_BODY_TIMEOUT, Limited::new(body, limit).collect()).await {
        Ok(Ok(collected)) => Ok(collected.to_bytes()),
        Ok(Err(error)) if error.downcast_ref::<LengthLimitError>().is_some() => Err(too_large()),
        Ok(Err(_)) => Err(ApiError::bad_request("unreadable_body", "The request body could not be read.")),
        Err(_) => Err(ApiError::new(
            StatusCode::REQUEST_TIMEOUT,
            "invalid_request_error",
            "request_timeout",
            "The request body was not received in time.",
        )),
    }
}

/// The models a channel's routes pin, in OpenAI's list format. Routes that
/// forward whatever model the client names have nothing to list.
async fn list_models(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let channel = match authenticate(&state, &headers) {
        Ok(channel) => channel,
        Err(refusal) => return refuse(refusal.into_error()),
    };
    let expose = state.config.expose_routing_headers;
    let created = state.started_at.timestamp();

    let mut seen = std::collections::HashSet::new();
    let data: Vec<_> = channel
        .router
        .routes()
        .iter()
        .filter_map(|route| route.model.as_deref().map(|model| (model, route.provider.kind)))
        .filter(|(model, _)| !model.is_empty() && seen.insert(*model))
        .map(|(model, kind)| {
            json!({
                "id": model,
                "object": "model",
                "created": created,
                "owned_by": if expose { kind.as_str() } else { "aidigest" },
            })
        })
        .collect();

    let body = json!({"object": "list", "data": data}).to_string();
    ([(CONTENT_TYPE, HeaderValue::from_static("application/json"))], body).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut headers = HeaderMap::new();
        for (name, value) in pairs {
            headers.insert(HeaderName::try_from(*name).unwrap(), HeaderValue::from_str(value).unwrap());
        }
        headers
    }

    #[test]
    fn the_key_is_read_from_either_header() {
        assert_eq!(presented_key(&headers(&[("x-api-key", "aid_one")])), Some("aid_one"));
        assert_eq!(presented_key(&headers(&[("authorization", "Bearer aid_two")])), Some("aid_two"));
        assert_eq!(presented_key(&headers(&[("authorization", "bearer aid_three")])), Some("aid_three"));
        assert_eq!(
            presented_key(&headers(&[("x-api-key", "aid_one"), ("authorization", "Bearer aid_two")])),
            Some("aid_one"),
            "x-api-key wins when both are present"
        );
        assert_eq!(presented_key(&headers(&[("authorization", "Basic dXNlcjpwYXNz")])), None);
        assert_eq!(presented_key(&headers(&[("x-api-key", "  ")])), None);
        assert_eq!(presented_key(&headers(&[])), None);
    }

    #[tokio::test]
    async fn oversized_bodies_are_refused_with_or_without_a_declared_length() {
        let declared = headers(&[("content-length", "4096")]);
        let error = read_body(&declared, Body::empty(), 1024).await.unwrap_err();
        assert_eq!(error.status, StatusCode::PAYLOAD_TOO_LARGE);

        let error = read_body(&HeaderMap::new(), Body::from(vec![b'x'; 2048]), 1024).await.unwrap_err();
        assert_eq!(error.status, StatusCode::PAYLOAD_TOO_LARGE);
        assert_eq!(error.code, "payload_too_large");

        let body = read_body(&HeaderMap::new(), Body::from("{}"), 1024).await.unwrap();
        assert_eq!(&body[..], b"{}");
    }
}
