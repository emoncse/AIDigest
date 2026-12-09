//! The admin API, under `/api/admin`.

pub mod auth;
pub mod channels;
pub mod events;
pub mod extract;
pub mod logs;
pub mod playground;
pub mod providers;
pub mod stats;

use axum::extract::State;
use axum::routing::{get, post};
use axum::{Json, Router, middleware};
use gateway_core::crypto::CHANNEL_KEY_PREFIX;
use gateway_core::{InjectionMode, ProviderKind, RoutingMode};
use http::HeaderValue;
use http::header::CACHE_CONTROL;
use serde_json::{Value, json};
use tower_http::compression::CompressionLayer;
use tower_http::set_header::SetResponseHeaderLayer;

use crate::error::ApiError;
use crate::state::AppState;

pub fn router(state: &AppState) -> Router<AppState> {
    let guarded = Router::new()
        .route("/meta", get(meta))
        .route("/providers", get(providers::list).post(providers::create))
        .route("/providers/test", post(providers::test))
        .route("/providers/{id}", get(providers::get).put(providers::update).delete(providers::delete))
        .route("/providers/{id}/models", get(providers::models))
        .route("/channels", get(channels::list).post(channels::create))
        .route("/channels/{id}", get(channels::get).put(channels::update).delete(channels::delete))
        .route("/channels/{id}/regenerate-key", post(channels::regenerate_key))
        .route("/logs", get(logs::search))
        .route("/logs/{id}", get(logs::get))
        .route("/stats/overview", get(stats::overview))
        .route("/events", get(events::stream))
        .route("/playground/{channel_id}/chat/completions", post(playground::chat))
        .route_layer(middleware::from_fn_with_state(state.clone(), auth::require_admin));

    let open = Router::new()
        .route("/auth/login", post(auth::login))
        .route("/auth/logout", post(auth::logout))
        .route("/auth/session", get(auth::session));

    let api = guarded
        .merge(open)
        .fallback(|| async { ApiError::not_found("Endpoint") })
        // Responses describe live configuration and must never be served stale.
        .layer(SetResponseHeaderLayer::if_not_present(CACHE_CONTROL, HeaderValue::from_static("no-store")))
        // Event streams are excluded by the layer's default predicate.
        .layer(CompressionLayer::new());

    Router::new().nest("/api/admin", api)
}

/// Static facts the dashboard needs to render its forms.
async fn meta(State(state): State<AppState>) -> Json<Value> {
    let provider_kinds: Vec<Value> = ProviderKind::ALL
        .iter()
        .map(|kind| {
            json!({
                "kind": kind.as_str(),
                "label": kind.label(),
                "default_base_url": kind.default_base_url(),
                "openai_compatible": kind.is_openai_compatible(),
            })
        })
        .collect();

    Json(json!({
        "version": env!("CARGO_PKG_VERSION"),
        "started_at": state.started_at,
        "provider_kinds": provider_kinds,
        "injection_modes": InjectionMode::ALL.map(InjectionMode::as_str),
        "routing_modes": RoutingMode::ALL.map(RoutingMode::as_str),
        "channel_key_prefix": CHANNEL_KEY_PREFIX,
        "limits": {
            "timeout_ms": {
                "min": channels::MIN_TIMEOUT_MS,
                "max": channels::MAX_TIMEOUT_MS,
                "default": channels::DEFAULT_TIMEOUT_MS,
            },
            "max_request_body_bytes": state.config.max_request_body_bytes,
        },
        "log_retention_days": state.config.log.retention.map(|retention| retention.as_secs() / 86_400),
        "log_max_body_bytes": state.config.log.max_body_bytes,
        "breaker": {
            "failure_threshold": state.config.breaker.failure_threshold,
            "cooldown_ms": u64::try_from(state.config.breaker.cooldown.as_millis()).unwrap_or(u64::MAX),
        },
        "expose_routing_headers": state.config.expose_routing_headers,
    }))
}
