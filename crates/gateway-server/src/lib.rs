//! AIDigest gateway server.
//!
//! One process serves three things on one port:
//!
//! * `/v1/*` — the OpenAI-compatible API, authenticated per channel
//!   ([`proxy`]);
//! * `/api/admin/*` — the control plane ([`admin`]);
//! * everything else — the embedded dashboard ([`ui`]).

pub mod admin;
pub mod config;
pub mod db;
pub mod error;
pub mod logger;
pub mod metrics;
pub mod net;
pub mod proxy;
pub mod reload;
pub mod server;
pub mod state;
pub mod systemd;
pub mod telemetry;
pub mod ui;

use std::any::Any;
use std::time::Duration;

use anyhow::Context;
use axum::extract::State;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use http::StatusCode;
use serde_json::json;
use sqlx::PgPool;
use tokio::task::JoinHandle;
use tower_http::catch_panic::CatchPanicLayer;
use tower_http::trace::{DefaultMakeSpan, DefaultOnFailure, DefaultOnResponse, TraceLayer};
use tracing::Level;

use crate::config::Config;
use crate::error::ApiError;
use crate::logger::Writer;
use crate::state::AppState;

/// How long shutdown waits for the audit writer to flush its queue.
const LOG_DRAIN_TIMEOUT: Duration = Duration::from_secs(15);

/// Time asked of systemd for the rest of shutdown, beyond the grace period and
/// the audit log flush: closing the database pool and leaving.
const STOP_MARGIN: Duration = Duration::from_secs(10);

/// A running gateway: its state and the background tasks that keep it.
pub struct Gateway {
    state: AppState,
    writer: JoinHandle<()>,
    background: Vec<JoinHandle<()>>,
}

impl Gateway {
    /// Loads the routing configuration and starts the background tasks. The
    /// schema must already be in place.
    pub async fn start(config: Config, db: PgPool) -> anyhow::Result<Self> {
        let (state, receiver) = AppState::new(config, db)?;
        // Fail fast: a gateway that cannot read its configuration would
        // answer every request with 401.
        state.reload_config().await.context("could not load the routing configuration")?;

        let writer = tokio::spawn(logger::run_writer(Writer {
            receiver,
            db: state.db.clone(),
            metrics: state.metrics.clone(),
            events: state.events.clone(),
            pipeline: state.config.log,
            shutdown: state.shutdown.clone(),
        }));

        let mut background = vec![
            tokio::spawn(reload::run_listener(state.clone())),
            tokio::spawn(state::run_metrics_ticker(state.clone())),
        ];
        if let Some(retention) = state.config.log.retention {
            background.push(tokio::spawn(logger::run_retention(state.db.clone(), retention, state.shutdown.clone())));
        }
        Ok(Self { state, writer, background })
    }

    pub fn state(&self) -> &AppState {
        &self.state
    }

    pub fn router(&self) -> Router {
        router(self.state.clone())
    }

    /// Stops the background tasks, after the audit writer has stored whatever
    /// is still queued. Call once connections have drained: an event emitted
    /// after this is lost.
    pub async fn shutdown(self) {
        self.state.draining.cancel();
        self.state.shutdown.cancel();
        match tokio::time::timeout(LOG_DRAIN_TIMEOUT, self.writer).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => tracing::error!(%error, "the audit log writer ended abnormally"),
            Err(_) => tracing::warn!("timed out flushing the audit log; some events were not stored"),
        }
        for task in self.background {
            task.abort();
        }
    }
}

/// The complete HTTP surface.
pub fn router(state: AppState) -> Router {
    // The access log is opt-in (`RUST_LOG=tower_http=debug`): at the default
    // level these spans are disabled and cost a single atomic load.
    let trace = TraceLayer::new_for_http()
        .make_span_with(DefaultMakeSpan::new().level(Level::DEBUG))
        .on_response(DefaultOnResponse::new().level(Level::DEBUG))
        .on_failure(DefaultOnFailure::new().level(Level::DEBUG));

    Router::new()
        .merge(proxy::router(&state))
        .merge(admin::router(&state))
        .route("/healthz", get(healthz))
        .route("/readyz", get(readyz))
        .fallback(ui::serve)
        .layer(trace)
        .layer(CatchPanicLayer::custom(panic_response))
        .with_state(state)
}

/// Liveness: the process is up and serving.
async fn healthz() -> Json<serde_json::Value> {
    Json(json!({ "status": "ok" }))
}

/// Readiness: the database answers, so configuration changes and audit logs
/// have somewhere to go. Requests are still routed from memory when it does
/// not; this endpoint is for orchestrators deciding where to send traffic.
async fn readyz(State(state): State<AppState>) -> Response {
    let ping = sqlx::query_scalar::<_, i32>("SELECT 1").fetch_one(&state.db);
    let database = matches!(tokio::time::timeout(Duration::from_secs(2), ping).await, Ok(Ok(1)));
    let body = Json(json!({
        "status": if database { "ready" } else { "degraded" },
        "database": database,
        "config_generation": state.cache.generation(),
    }));
    (if database { StatusCode::OK } else { StatusCode::SERVICE_UNAVAILABLE }, body).into_response()
}

fn panic_response(panic: Box<dyn Any + Send + 'static>) -> Response {
    let detail = panic
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| panic.downcast_ref::<&str>().copied())
        .unwrap_or("non-string panic payload");
    tracing::error!(panic = detail, "a request handler panicked");
    ApiError::internal().into_response()
}

/// Runs the gateway until the process is told to stop.
pub async fn run(config: Config) -> anyhow::Result<()> {
    state::install_crypto_provider();
    let tls = config.tls.as_ref().map(server::tls_acceptor).transpose()?;

    let pool = db::connect(&config).await?;
    if config.run_migrations {
        db::MIGRATOR.run(&pool).await.context("database migration failed")?;
    }

    let listener = tokio::net::TcpListener::bind(config.bind_addr)
        .await
        .with_context(|| format!("could not listen on {}", config.bind_addr))?;
    let address = listener.local_addr().unwrap_or(config.bind_addr);
    let grace = config.shutdown_grace;

    let gateway = Gateway::start(config, pool).await?;
    let state = gateway.state().clone();
    tracing::info!(
        %address,
        tls = tls.is_some(),
        channels = state.cache.channels().len(),
        version = env!("CARGO_PKG_VERSION"),
        "AIDigest gateway is listening"
    );
    systemd::ready(&format!("Listening on {address}{}", if tls.is_some() { " (TLS)" } else { "" }));

    let draining = state.draining.clone();
    tokio::spawn(async move {
        shutdown_signal().await;
        tracing::info!("shutdown requested; draining connections");
        systemd::stopping(grace + LOG_DRAIN_TIMEOUT + STOP_MARGIN);
        draining.cancel();
    });

    server::serve(listener, gateway.router(), tls, state.draining.clone().cancelled_owned(), grace).await;
    gateway.shutdown().await;
    state.db.close().await;
    tracing::info!("AIDigest gateway stopped");
    Ok(())
}

async fn shutdown_signal() {
    let interrupt = async {
        if tokio::signal::ctrl_c().await.is_err() {
            std::future::pending::<()>().await;
        }
    };
    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = interrupt => {}
        () = terminate => {}
    }
}
