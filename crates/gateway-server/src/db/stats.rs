//! Aggregates over the audit log for the dashboard overview.
//!
//! "Errors" excludes status 499: a client that hangs up is recorded, but it
//! is not a failure of the gateway or of a provider and must not move the
//! error rate.

use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::PgPool;
use uuid::Uuid;

#[derive(Debug, Serialize)]
pub struct Totals {
    pub requests: i64,
    pub errors: i64,
    pub cancelled: i64,
    pub failovers: i64,
    pub streams: i64,
    pub prompt_tokens: i64,
    pub completion_tokens: i64,
    pub p50_latency_ms: Option<f64>,
    pub p95_latency_ms: Option<f64>,
    pub p50_ttft_ms: Option<f64>,
    pub p95_ttft_ms: Option<f64>,
    pub avg_overhead_us: Option<f64>,
}

pub async fn totals(db: &PgPool, since: DateTime<Utc>) -> sqlx::Result<Totals> {
    sqlx::query_as!(
        Totals,
        r#"
        SELECT count(*) AS "requests!",
               count(*) FILTER (WHERE status_code >= 400 AND status_code <> 499) AS "errors!",
               count(*) FILTER (WHERE status_code = 499) AS "cancelled!",
               count(*) FILTER (WHERE attempt_count > 1) AS "failovers!",
               count(*) FILTER (WHERE stream) AS "streams!",
               coalesce(sum(prompt_tokens), 0)::bigint AS "prompt_tokens!",
               coalesce(sum(completion_tokens), 0)::bigint AS "completion_tokens!",
               percentile_cont(0.5) WITHIN GROUP (ORDER BY latency_ms) AS p50_latency_ms,
               percentile_cont(0.95) WITHIN GROUP (ORDER BY latency_ms) AS p95_latency_ms,
               percentile_cont(0.5) WITHIN GROUP (ORDER BY ttft_ms) AS p50_ttft_ms,
               percentile_cont(0.95) WITHIN GROUP (ORDER BY ttft_ms) AS p95_ttft_ms,
               avg(overhead_us)::float8 AS avg_overhead_us
        FROM gateway_logs
        WHERE created_at >= $1
        "#,
        since
    )
    .fetch_one(db)
    .await
}

#[derive(Debug, Serialize)]
pub struct Bucket {
    pub bucket: DateTime<Utc>,
    pub requests: i64,
    pub errors: i64,
    pub tokens: i64,
    pub p50_latency_ms: Option<f64>,
    pub p95_latency_ms: Option<f64>,
    pub p50_ttft_ms: Option<f64>,
}

/// Buckets with traffic only, oldest first. The caller fills the gaps.
pub async fn series(db: &PgPool, since: DateTime<Utc>, bucket_seconds: f64) -> sqlx::Result<Vec<Bucket>> {
    sqlx::query_as!(
        Bucket,
        r#"
        SELECT date_bin(make_interval(secs => $2::float8), created_at, $1::timestamptz) AS "bucket!",
               count(*) AS "requests!",
               count(*) FILTER (WHERE status_code >= 400 AND status_code <> 499) AS "errors!",
               coalesce(sum(total_tokens), 0)::bigint AS "tokens!",
               percentile_cont(0.5) WITHIN GROUP (ORDER BY latency_ms) AS p50_latency_ms,
               percentile_cont(0.95) WITHIN GROUP (ORDER BY latency_ms) AS p95_latency_ms,
               percentile_cont(0.5) WITHIN GROUP (ORDER BY ttft_ms) AS p50_ttft_ms
        FROM gateway_logs
        WHERE created_at >= $1
        GROUP BY 1
        ORDER BY 1
        "#,
        since,
        bucket_seconds
    )
    .fetch_all(db)
    .await
}

#[derive(Debug, Serialize)]
pub struct ProviderStat {
    pub provider_id: Option<Uuid>,
    pub provider_name: Option<String>,
    pub provider_kind: Option<String>,
    pub requests: i64,
    pub errors: i64,
    pub tokens: i64,
    pub avg_latency_ms: Option<f64>,
    pub p95_latency_ms: Option<f64>,
}

/// Traffic by the provider that produced each final outcome. Requests that
/// never reached a provider are grouped under a NULL name.
pub async fn by_provider(db: &PgPool, since: DateTime<Utc>) -> sqlx::Result<Vec<ProviderStat>> {
    sqlx::query_as!(
        ProviderStat,
        r#"
        SELECT provider_id, provider_name, provider_kind,
               count(*) AS "requests!",
               count(*) FILTER (WHERE status_code >= 400 AND status_code <> 499) AS "errors!",
               coalesce(sum(total_tokens), 0)::bigint AS "tokens!",
               avg(latency_ms)::float8 AS avg_latency_ms,
               percentile_cont(0.95) WITHIN GROUP (ORDER BY latency_ms) AS p95_latency_ms
        FROM gateway_logs
        WHERE created_at >= $1
        GROUP BY provider_id, provider_name, provider_kind
        ORDER BY count(*) DESC, provider_name
        "#,
        since
    )
    .fetch_all(db)
    .await
}

#[derive(Debug, Serialize)]
pub struct ChannelStat {
    pub channel_id: Uuid,
    pub channel_name: String,
    pub requests: i64,
    pub errors: i64,
    pub tokens: i64,
    pub avg_latency_ms: Option<f64>,
}

pub async fn by_channel(db: &PgPool, since: DateTime<Utc>) -> sqlx::Result<Vec<ChannelStat>> {
    sqlx::query_as!(
        ChannelStat,
        r#"
        SELECT channel_id, max(channel_name) AS "channel_name!",
               count(*) AS "requests!",
               count(*) FILTER (WHERE status_code >= 400 AND status_code <> 499) AS "errors!",
               coalesce(sum(total_tokens), 0)::bigint AS "tokens!",
               avg(latency_ms)::float8 AS avg_latency_ms
        FROM gateway_logs
        WHERE created_at >= $1
        GROUP BY channel_id
        ORDER BY count(*) DESC, max(channel_name)
        "#,
        since
    )
    .fetch_all(db)
    .await
}

#[derive(Debug, Serialize)]
pub struct Alert {
    pub id: Uuid,
    pub created_at: DateTime<Utc>,
    pub channel_name: String,
    pub provider_name: Option<String>,
    pub model_used: Option<String>,
    pub status_code: i32,
    pub error_kind: Option<String>,
    pub error_message: Option<String>,
    pub attempt_count: i32,
}

/// The most recent requests that failed or needed a failover. The predicate
/// is written exactly as the partial index `gateway_logs_problem_idx` is
/// defined so that the planner can use it.
pub async fn recent_alerts(db: &PgPool, since: DateTime<Utc>, limit: i64) -> sqlx::Result<Vec<Alert>> {
    sqlx::query_as!(
        Alert,
        r#"
        SELECT id, created_at, channel_name, provider_name, model_used, status_code,
               error_kind, error_message, attempt_count
        FROM gateway_logs
        WHERE (status_code >= 400 OR attempt_count > 1)
          AND created_at >= $1
        ORDER BY created_at DESC
        LIMIT $2
        "#,
        since,
        limit
    )
    .fetch_all(db)
    .await
}
