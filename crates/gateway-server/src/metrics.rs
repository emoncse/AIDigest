//! Live, in-memory metrics for the dashboard.
//!
//! Historical charts come from PostgreSQL. These numbers cover the last few
//! minutes and are pushed to the dashboard over SSE, so they stay current even
//! while the database is slow or briefly unavailable.
//!
//! The request path touches exactly one thing here: the in-flight gauge, an
//! atomic. Everything else is fed by the log writer task after the response
//! has gone out, so the mutex below is never contended by a request.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use chrono::{DateTime, Utc};
use gateway_core::GatewayLog;
use parking_lot::Mutex;
use serde::Serialize;
use uuid::Uuid;

/// How far back samples are kept.
const WINDOW_MS: u64 = 5 * 60 * 1000;
/// The span the headline numbers are computed over.
const HEADLINE_MS: u64 = 60 * 1000;
/// The span the request rate is averaged over.
const RATE_MS: u64 = 10 * 1000;
/// Hard cap on retained samples, whatever the traffic.
const MAX_SAMPLES: usize = 100_000;
const SERIES_SECONDS: usize = 60;

#[derive(Debug)]
struct Sample {
    at_ms: u64,
    error: bool,
    failed_over: bool,
    latency_ms: u32,
    ttft_ms: Option<u32>,
    tokens: u32,
    provider: Option<Arc<str>>,
}

#[derive(Debug, Default)]
pub struct LiveMetrics {
    in_flight: AtomicU64,
    pub logs_written: AtomicU64,
    pub logs_dropped: AtomicU64,
    pub logs_failed: AtomicU64,
    pub auth_failures: AtomicU64,
    samples: Mutex<VecDeque<Sample>>,
}

/// Decrements the in-flight gauge when the request it was issued for ends,
/// however it ends.
#[derive(Debug)]
pub struct InFlight(Arc<LiveMetrics>);

impl Drop for InFlight {
    fn drop(&mut self) {
        self.0.in_flight.fetch_sub(1, Ordering::Relaxed);
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct SeriesPoint {
    /// Seconds before the snapshot; 0 is the current second.
    pub seconds_ago: u32,
    pub requests: u32,
    pub errors: u32,
}

#[derive(Clone, Debug, Serialize)]
pub struct ProviderShare {
    pub provider: String,
    pub requests: u64,
    pub errors: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct MetricsSnapshot {
    pub at: DateTime<Utc>,
    pub in_flight: u64,
    pub requests_per_second: f64,
    pub requests_1m: u64,
    pub errors_1m: u64,
    pub failovers_1m: u64,
    pub error_rate_1m: f64,
    pub tokens_1m: u64,
    pub p50_latency_ms: Option<u32>,
    pub p95_latency_ms: Option<u32>,
    pub p50_ttft_ms: Option<u32>,
    pub p95_ttft_ms: Option<u32>,
    pub log_queue_depth: usize,
    pub log_queue_capacity: usize,
    pub logs_written: u64,
    pub logs_dropped: u64,
    pub logs_failed: u64,
    pub auth_failures: u64,
    pub config_generation: u64,
    /// The last minute, oldest second first.
    pub series: Vec<SeriesPoint>,
    pub providers: Vec<ProviderShare>,
}

/// One finished request, as pushed to the dashboard's live feed.
#[derive(Clone, Debug, Serialize)]
pub struct RequestSummary {
    pub id: Uuid,
    pub created_at: DateTime<Utc>,
    pub source: &'static str,
    pub channel_name: String,
    pub provider_name: Option<String>,
    pub model: Option<String>,
    pub stream: bool,
    pub status_code: u16,
    pub error_kind: Option<&'static str>,
    pub error_message: Option<String>,
    pub attempt_count: usize,
    pub latency_ms: u64,
    pub ttft_ms: Option<u64>,
    pub total_tokens: Option<u64>,
}

impl RequestSummary {
    pub fn of(log: &GatewayLog) -> Self {
        Self {
            id: log.id,
            created_at: log.created_at,
            source: log.source.as_str(),
            channel_name: log.channel_name.to_string(),
            provider_name: log.provider_name.as_deref().map(str::to_owned),
            model: log.model_used.clone(),
            stream: log.stream,
            status_code: log.status_code,
            error_kind: log.error_kind,
            error_message: log.error_message.clone(),
            attempt_count: log.tried(),
            latency_ms: log.latency_ms,
            ttft_ms: log.ttft_ms,
            total_tokens: log.usage.as_ref().map(|usage| usage.total_tokens),
        }
    }
}

/// What the dashboard's event stream carries.
#[derive(Clone, Debug)]
pub enum LiveEvent {
    Metrics(Arc<MetricsSnapshot>),
    Request(Arc<RequestSummary>),
}

impl LiveEvent {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Metrics(_) => "metrics",
            Self::Request(_) => "request",
        }
    }

    pub fn to_json(&self) -> serde_json::Result<String> {
        match self {
            Self::Metrics(snapshot) => serde_json::to_string(snapshot),
            Self::Request(summary) => serde_json::to_string(summary),
        }
    }
}

/// Values needed for a snapshot that live outside this module.
#[derive(Clone, Copy, Debug, Default)]
pub struct SnapshotContext {
    pub now_ms: u64,
    pub log_queue_depth: usize,
    pub log_queue_capacity: usize,
    pub config_generation: u64,
}

impl LiveMetrics {
    pub fn begin_request(self: &Arc<Self>) -> InFlight {
        self.in_flight.fetch_add(1, Ordering::Relaxed);
        InFlight(Arc::clone(self))
    }

    pub fn in_flight(&self) -> u64 {
        self.in_flight.load(Ordering::Relaxed)
    }

    /// Records a finished request. Called by the log writer, off the request path.
    pub fn record(&self, log: &GatewayLog, now_ms: u64) {
        let sample = Sample {
            at_ms: now_ms,
            error: log.is_error(),
            failed_over: log.failed_over(),
            latency_ms: clamp_u32(log.latency_ms),
            ttft_ms: log.ttft_ms.map(clamp_u32),
            tokens: log.usage.as_ref().map_or(0, |usage| clamp_u32(usage.total_tokens)),
            provider: log.provider_name.clone(),
        };
        let mut samples = self.samples.lock();
        samples.push_back(sample);
        prune(&mut samples, now_ms);
    }

    pub fn snapshot(&self, context: SnapshotContext) -> MetricsSnapshot {
        let now_ms = context.now_ms;
        let headline_from = now_ms.saturating_sub(HEADLINE_MS);
        let rate_from = now_ms.saturating_sub(RATE_MS);

        let mut requests = 0_u64;
        let mut errors = 0_u64;
        let mut failovers = 0_u64;
        let mut tokens = 0_u64;
        let mut recent = 0_u64;
        let mut latencies: Vec<u32> = Vec::new();
        let mut ttfts: Vec<u32> = Vec::new();
        let mut series = vec![(0_u32, 0_u32); SERIES_SECONDS];
        let mut providers: BTreeMap<Arc<str>, (u64, u64)> = BTreeMap::new();

        {
            let mut samples = self.samples.lock();
            prune(&mut samples, now_ms);
            for sample in samples.iter().rev() {
                if sample.at_ms < headline_from {
                    break;
                }
                requests += 1;
                errors += u64::from(sample.error);
                failovers += u64::from(sample.failed_over);
                tokens += u64::from(sample.tokens);
                recent += u64::from(sample.at_ms >= rate_from);
                latencies.push(sample.latency_ms);
                ttfts.extend(sample.ttft_ms);

                let seconds_ago = usize::try_from(now_ms.saturating_sub(sample.at_ms) / 1000).unwrap_or(usize::MAX);
                if let Some(slot) = series.get_mut(seconds_ago) {
                    slot.0 += 1;
                    slot.1 += u32::from(sample.error);
                }
                if let Some(provider) = &sample.provider {
                    let entry = providers.entry(Arc::clone(provider)).or_default();
                    entry.0 += 1;
                    entry.1 += u64::from(sample.error);
                }
            }
        }

        let mut providers: Vec<ProviderShare> = providers
            .into_iter()
            .map(|(provider, (requests, errors))| ProviderShare { provider: provider.to_string(), requests, errors })
            .collect();
        providers.sort_by(|a, b| b.requests.cmp(&a.requests).then_with(|| a.provider.cmp(&b.provider)));

        MetricsSnapshot {
            at: Utc::now(),
            in_flight: self.in_flight(),
            requests_per_second: recent as f64 / (RATE_MS as f64 / 1000.0),
            requests_1m: requests,
            errors_1m: errors,
            failovers_1m: failovers,
            error_rate_1m: if requests == 0 { 0.0 } else { errors as f64 / requests as f64 },
            tokens_1m: tokens,
            p50_latency_ms: percentile(&mut latencies, 0.50),
            p95_latency_ms: percentile(&mut latencies, 0.95),
            p50_ttft_ms: percentile(&mut ttfts, 0.50),
            p95_ttft_ms: percentile(&mut ttfts, 0.95),
            log_queue_depth: context.log_queue_depth,
            log_queue_capacity: context.log_queue_capacity,
            logs_written: self.logs_written.load(Ordering::Relaxed),
            logs_dropped: self.logs_dropped.load(Ordering::Relaxed),
            logs_failed: self.logs_failed.load(Ordering::Relaxed),
            auth_failures: self.auth_failures.load(Ordering::Relaxed),
            config_generation: context.config_generation,
            series: series
                .into_iter()
                .enumerate()
                .rev()
                .map(|(seconds_ago, (requests, errors))| SeriesPoint {
                    seconds_ago: u32::try_from(seconds_ago).unwrap_or(u32::MAX),
                    requests,
                    errors,
                })
                .collect(),
            providers,
        }
    }
}

fn prune(samples: &mut VecDeque<Sample>, now_ms: u64) {
    let cutoff = now_ms.saturating_sub(WINDOW_MS);
    while samples.front().is_some_and(|sample| sample.at_ms < cutoff) || samples.len() > MAX_SAMPLES {
        samples.pop_front();
    }
}

fn clamp_u32(value: u64) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

/// Nearest-rank percentile. Sorts `values` in place.
fn percentile(values: &mut [u32], quantile: f64) -> Option<u32> {
    if values.is_empty() {
        return None;
    }
    values.sort_unstable();
    let rank = (quantile * values.len() as f64).ceil() as usize;
    values.get(rank.clamp(1, values.len()) - 1).copied()
}

#[cfg(test)]
mod tests {
    use gateway_core::{AttemptOutcome, AttemptRecord, LogSource, ProviderKind, ResponseCapture, RoutingMode, Usage};

    use super::*;

    fn log(status: u16, latency_ms: u64, provider: &str, attempts: usize) -> GatewayLog {
        let attempt = AttemptRecord {
            provider_id: Uuid::nil(),
            provider: provider.to_owned(),
            kind: ProviderKind::OpenAi,
            model: "m".to_owned(),
            status: Some(status),
            outcome: AttemptOutcome::Success,
            error: None,
            latency_ms,
        };
        GatewayLog {
            id: Uuid::now_v7(),
            created_at: Utc::now(),
            source: LogSource::Api,
            channel_id: Uuid::nil(),
            channel_name: Arc::from("channel"),
            routing_mode: RoutingMode::Sequential,
            provider_id: Some(Uuid::nil()),
            provider_name: Some(Arc::from(provider)),
            provider_kind: Some(ProviderKind::OpenAi),
            model_requested: "m".to_owned(),
            model_used: Some("m".to_owned()),
            stream: true,
            status_code: status,
            error_kind: None,
            error_message: None,
            finish_reason: None,
            attempts: vec![attempt; attempts],
            injection_mode: None,
            injected_prompt: None,
            request_preview: None,
            request_body: None,
            upstream_body: None,
            response: ResponseCapture::None,
            ttft_ms: Some(latency_ms / 2),
            latency_ms,
            overhead_us: 100,
            usage: Some(Usage::new(10, 5)),
            client_ip: None,
            user_agent: None,
        }
    }

    fn context(now_ms: u64) -> SnapshotContext {
        SnapshotContext { now_ms, ..SnapshotContext::default() }
    }

    #[test]
    fn an_idle_gateway_reports_zeros_not_garbage() {
        let snapshot = LiveMetrics::default().snapshot(context(1_000_000));
        assert_eq!(snapshot.requests_1m, 0);
        assert_eq!(snapshot.error_rate_1m, 0.0);
        assert_eq!(snapshot.p50_latency_ms, None);
        assert_eq!(snapshot.series.len(), SERIES_SECONDS);
        assert!(snapshot.providers.is_empty());
    }

    #[test]
    fn headline_numbers_cover_the_last_minute() {
        let metrics = LiveMetrics::default();
        let now = 1_000_000;
        metrics.record(&log(200, 100, "openai", 1), now - 90_000); // too old for the headline
        for latency in 1..=100 {
            metrics.record(&log(200, latency, "openai", 1), now - 30_000);
        }
        metrics.record(&log(502, 900, "gemini", 2), now - 2_000);
        metrics.record(&log(499, 50, "gemini", 1), now - 1_000);

        let snapshot = metrics.snapshot(context(now));
        assert_eq!(snapshot.requests_1m, 102);
        assert_eq!(snapshot.errors_1m, 1, "a client disconnect is not an error");
        assert_eq!(snapshot.failovers_1m, 1);
        assert_eq!(snapshot.tokens_1m, 102 * 15);
        assert_eq!(snapshot.p50_latency_ms, Some(50));
        assert_eq!(snapshot.p95_latency_ms, Some(96));
        assert!((snapshot.requests_per_second - 0.2).abs() < 1e-9, "two requests in the last ten seconds");
        assert!((snapshot.error_rate_1m - 1.0 / 102.0).abs() < 1e-9);

        assert_eq!(snapshot.providers[0].provider, "openai");
        assert_eq!((snapshot.providers[0].requests, snapshot.providers[0].errors), (100, 0));
        assert_eq!((snapshot.providers[1].requests, snapshot.providers[1].errors), (2, 1));
    }

    #[test]
    fn the_series_runs_oldest_second_first() {
        let metrics = LiveMetrics::default();
        let now = 1_000_000;
        metrics.record(&log(200, 10, "a", 1), now - 59_500);
        metrics.record(&log(500, 10, "a", 1), now - 500);
        metrics.record(&log(200, 10, "a", 1), now);

        let series = metrics.snapshot(context(now)).series;
        assert_eq!(series.first().map(|p| (p.seconds_ago, p.requests)), Some((59, 1)));
        assert_eq!(series.last().map(|p| (p.seconds_ago, p.requests, p.errors)), Some((0, 2, 1)));
    }

    #[test]
    fn old_samples_are_forgotten() {
        let metrics = LiveMetrics::default();
        metrics.record(&log(200, 10, "a", 1), 1_000);
        metrics.record(&log(200, 10, "a", 1), 1_000 + WINDOW_MS + 1);
        assert_eq!(metrics.samples.lock().len(), 1);
    }

    #[test]
    fn the_in_flight_gauge_follows_its_guards() {
        let metrics = Arc::new(LiveMetrics::default());
        let first = metrics.begin_request();
        let second = metrics.begin_request();
        assert_eq!(metrics.in_flight(), 2);
        drop(first);
        assert_eq!(metrics.in_flight(), 1);
        drop(second);
        assert_eq!(metrics.in_flight(), 0);
    }

    #[test]
    fn percentiles_use_the_nearest_rank() {
        assert_eq!(percentile(&mut [], 0.5), None);
        assert_eq!(percentile(&mut [7], 0.95), Some(7));
        assert_eq!(percentile(&mut [30, 10, 20, 40], 0.5), Some(20));
        assert_eq!(percentile(&mut [30, 10, 20, 40], 0.95), Some(40));
    }
}
