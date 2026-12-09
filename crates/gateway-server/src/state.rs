//! Process-wide shared state.

use std::ops::Deref;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use chrono::{DateTime, Utc};
use gateway_core::routing::monotonic_ms;
use gateway_core::{GatewayLog, KeyVault, StateCache};
use sqlx::PgPool;
use tokio::sync::{broadcast, mpsc};
use tokio_util::sync::CancellationToken;

use crate::admin::auth::{LoginLimiter, Sessions};
use crate::config::Config;
use crate::logger::LogSink;
use crate::metrics::{LiveEvent, LiveMetrics, MetricsSnapshot, SnapshotContext};

/// Buffered dashboard events per subscriber before a slow one starts skipping.
const EVENT_BUFFER: usize = 256;

#[derive(Clone)]
pub struct AppState(Arc<Inner>);

pub struct Inner {
    pub config: Config,
    pub db: PgPool,
    /// The routing configuration requests are served from.
    pub cache: StateCache,
    pub vault: KeyVault,
    /// Shared upstream client: one connection pool for every provider.
    pub http: reqwest::Client,
    pub logs: LogSink,
    pub metrics: Arc<LiveMetrics>,
    pub events: broadcast::Sender<LiveEvent>,
    pub sessions: Sessions,
    pub login_limiter: LoginLimiter,
    /// Cancelled first, when the process is asked to stop: the listener stops
    /// accepting and open-ended responses (the dashboard's event stream) end,
    /// while requests that are in progress run to completion.
    pub draining: CancellationToken,
    /// Cancelled last, once connections have drained: background tasks flush
    /// and stop.
    pub shutdown: CancellationToken,
    pub started_at: DateTime<Utc>,
    /// Serialises configuration reloads; see [`AppState::reload_config`].
    pub(crate) reload_lock: tokio::sync::Mutex<()>,
}

impl Deref for AppState {
    type Target = Inner;

    fn deref(&self) -> &Inner {
        &self.0
    }
}

impl AppState {
    /// Builds the state and hands back the receiving end of the audit queue
    /// for the writer task.
    pub fn new(config: Config, db: PgPool) -> anyhow::Result<(Self, mpsc::Receiver<GatewayLog>)> {
        install_crypto_provider();
        let vault = KeyVault::from_encoded(config.master_key.expose()).context("MASTER_KEY is not usable")?;
        let http = reqwest::Client::builder()
            .user_agent(concat!("aidigest/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(config.upstream_connect_timeout)
            .pool_idle_timeout(config.upstream_pool_idle_timeout)
            .pool_max_idle_per_host(64)
            .tcp_nodelay(true)
            .tcp_keepalive(Duration::from_secs(60))
            .http2_adaptive_window(true)
            // A redirect from an API endpoint means a wrong base URL, and
            // following one would replay the credential to another host.
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .context("could not build the upstream HTTP client")?;

        let metrics = Arc::new(LiveMetrics::default());
        let (logs, receiver) = LogSink::channel(config.log.queue_capacity, Arc::clone(&metrics));
        let (events, _) = broadcast::channel(EVENT_BUFFER);

        let inner = Inner {
            cache: StateCache::new(config.breaker),
            sessions: Sessions::new(config.admin_token.expose(), config.session_ttl),
            login_limiter: LoginLimiter::default(),
            vault,
            http,
            logs,
            metrics,
            events,
            draining: CancellationToken::new(),
            shutdown: CancellationToken::new(),
            started_at: Utc::now(),
            reload_lock: tokio::sync::Mutex::new(()),
            db,
            config,
        };
        Ok((Self(Arc::new(inner)), receiver))
    }

    pub fn metrics_snapshot(&self) -> MetricsSnapshot {
        self.metrics.snapshot(SnapshotContext {
            now_ms: monotonic_ms(),
            log_queue_depth: self.logs.depth(),
            log_queue_capacity: self.logs.capacity(),
            config_generation: self.cache.generation(),
        })
    }
}

/// Selects aws-lc-rs as the process-wide TLS provider for the listener, the
/// upstream client and PostgreSQL. Idempotent.
pub fn install_crypto_provider() {
    // An error only means a provider is already installed.
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
}

/// Publishes a metrics snapshot once a second while a dashboard is connected.
pub async fn run_metrics_ticker(state: AppState) {
    let mut interval = tokio::time::interval(Duration::from_secs(1));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            _ = interval.tick() => {}
            () = state.shutdown.cancelled() => return,
        }
        if state.events.receiver_count() > 0 {
            let _ = state.events.send(LiveEvent::Metrics(Arc::new(state.metrics_snapshot())));
        }
    }
}
