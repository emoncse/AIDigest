//! Aggregates for the dashboard overview.

use axum::Json;
use axum::extract::State;
use chrono::{DateTime, Duration, DurationRound, Utc};
use serde::{Deserialize, Serialize};

use super::extract::ApiQuery;
use crate::db::stats::{self, Alert, Bucket, ChannelStat, ProviderStat, Totals};
use crate::error::{ApiError, ApiResult};
use crate::metrics::MetricsSnapshot;
use crate::state::AppState;

const ALERT_LIMIT: i64 = 25;

/// A selectable time range and the bucket width its chart uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Window {
    name: &'static str,
    span: Duration,
    bucket: Duration,
}

const WINDOWS: [Window; 4] = [
    Window { name: "1h", span: Duration::hours(1), bucket: Duration::minutes(1) },
    Window { name: "6h", span: Duration::hours(6), bucket: Duration::minutes(5) },
    Window { name: "24h", span: Duration::hours(24), bucket: Duration::minutes(15) },
    Window { name: "7d", span: Duration::days(7), bucket: Duration::hours(2) },
];

#[derive(Deserialize)]
pub struct OverviewQuery {
    window: Option<String>,
}

#[derive(Serialize)]
pub struct Overview {
    window: &'static str,
    since: DateTime<Utc>,
    until: DateTime<Utc>,
    bucket_seconds: i64,
    totals: Totals,
    /// One point per bucket across the whole window, including empty ones.
    series: Vec<Bucket>,
    providers: Vec<ProviderStat>,
    channels: Vec<ChannelStat>,
    /// Recent requests that failed or needed a failover, newest first.
    alerts: Vec<Alert>,
    /// The last minute, from memory rather than from the database.
    live: MetricsSnapshot,
}

pub async fn overview(
    State(state): State<AppState>,
    ApiQuery(query): ApiQuery<OverviewQuery>,
) -> ApiResult<Json<Overview>> {
    let requested = query.window.as_deref().unwrap_or("24h");
    let window = WINDOWS
        .iter()
        .copied()
        .find(|window| window.name == requested)
        .ok_or_else(|| ApiError::bad_request("invalid_window", "window must be one of 1h, 6h, 24h, 7d"))?;

    let until = Utc::now();
    // Aligned to a bucket boundary, so the first bucket is a whole one.
    let since = (until - window.span).duration_trunc(window.bucket).unwrap_or(until - window.span);
    let bucket_seconds = window.bucket.num_seconds();

    let (totals, buckets, providers, channels, alerts) = tokio::try_join!(
        stats::totals(&state.db, since),
        stats::series(&state.db, since, bucket_seconds as f64),
        stats::by_provider(&state.db, since),
        stats::by_channel(&state.db, since),
        stats::recent_alerts(&state.db, since, ALERT_LIMIT),
    )?;

    Ok(Json(Overview {
        window: window.name,
        since,
        until,
        bucket_seconds,
        totals,
        series: fill_gaps(buckets, since, until, window.bucket),
        providers,
        channels,
        alerts,
        live: state.metrics_snapshot(),
    }))
}

/// The query returns only buckets that saw traffic. A chart needs the quiet
/// ones too, or it draws a line straight across an outage.
fn fill_gaps(buckets: Vec<Bucket>, since: DateTime<Utc>, until: DateTime<Utc>, step: Duration) -> Vec<Bucket> {
    let mut filled = Vec::new();
    let mut buckets = buckets.into_iter().peekable();
    let mut at = since;
    while at <= until {
        match buckets.next_if(|bucket| bucket.bucket <= at) {
            Some(bucket) => filled.push(Bucket { bucket: at, ..bucket }),
            None => filled.push(Bucket {
                bucket: at,
                requests: 0,
                errors: 0,
                tokens: 0,
                p50_latency_ms: None,
                p95_latency_ms: None,
                p50_ttft_ms: None,
            }),
        }
        at += step;
    }
    filled
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bucket(at: DateTime<Utc>, requests: i64) -> Bucket {
        Bucket {
            bucket: at,
            requests,
            errors: 0,
            tokens: 0,
            p50_latency_ms: Some(1.0),
            p95_latency_ms: Some(2.0),
            p50_ttft_ms: None,
        }
    }

    #[test]
    fn quiet_buckets_are_filled_with_zeros() {
        let since = DateTime::from_timestamp(1_800_000_000, 0).unwrap();
        let step = Duration::minutes(15);
        let until = since + Duration::minutes(50);
        let series = fill_gaps(vec![bucket(since + step, 4), bucket(since + step * 3, 2)], since, until, step);

        let requests: Vec<i64> = series.iter().map(|point| point.requests).collect();
        assert_eq!(requests, [0, 4, 0, 2]);
        assert_eq!(series[0].p50_latency_ms, None, "no traffic means no latency, not zero latency");
        assert_eq!(series[1].p50_latency_ms, Some(1.0));
        assert!(series.windows(2).all(|pair| pair[1].bucket - pair[0].bucket == step));
    }

    #[test]
    fn every_window_divides_evenly_into_its_buckets() {
        for window in WINDOWS {
            assert_eq!(window.span.num_seconds() % window.bucket.num_seconds(), 0, "{}", window.name);
            let points = window.span.num_seconds() / window.bucket.num_seconds();
            assert!((48..=100).contains(&points), "{}: {points} points", window.name);
        }
    }
}
