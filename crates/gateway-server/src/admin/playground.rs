//! The playground's backend: a chat completion on a channel chosen by id.
//!
//! It runs the same pipeline as `/v1/chat/completions` — prompt injection,
//! routing, failover, audit logging — so what the operator sees is what a
//! client with that channel's key would get. The request is authorised by the
//! admin session instead of a channel key, which is how a channel can be tried
//! out without anyone having to keep its key around, and before it is enabled.

use std::time::Instant;

use axum::extract::{Request, State};
use axum::response::{IntoResponse, Response};
use gateway_core::LogSource;
use uuid::Uuid;

use super::extract::ApiPath;
use crate::error::ApiError;
use crate::proxy;
use crate::state::AppState;

pub async fn chat(State(state): State<AppState>, ApiPath(channel_id): ApiPath<Uuid>, request: Request) -> Response {
    let started = Instant::now();
    let Some(channel) = state.cache.channel_by_id(channel_id) else {
        return ApiError::not_found("Channel").into_response();
    };
    let (parts, body) = request.into_parts();
    proxy::serve_chat(&state, &channel, LogSource::Playground, started, &parts, body).await
}
