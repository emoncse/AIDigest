//! The audit log table: bulk insert, search, detail and retention.

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use sqlx::PgPool;
use uuid::Uuid;

/// One audit row, fully prepared for insertion: every value is already the
/// text or number the column takes, and every JSON document is already known
/// to be something `jsonb` accepts.
#[derive(Clone, Debug)]
pub struct LogRow {
    pub id: Uuid,
    pub created_at: DateTime<Utc>,
    pub source: String,
    pub channel_id: Uuid,
    pub channel_name: String,
    pub routing_mode: String,
    pub provider_id: Option<Uuid>,
    pub provider_name: Option<String>,
    pub provider_kind: Option<String>,
    pub model_requested: String,
    pub model_used: Option<String>,
    pub stream: bool,
    pub status_code: i32,
    pub error_kind: Option<String>,
    pub error_message: Option<String>,
    pub finish_reason: Option<String>,
    pub attempt_count: i32,
    pub attempts: String,
    pub injection_mode: Option<String>,
    pub injected_prompt: Option<String>,
    pub request_preview: Option<String>,
    pub response_preview: Option<String>,
    pub request_body: Option<String>,
    pub upstream_body: Option<String>,
    pub response_body: Option<String>,
    pub ttft_ms: Option<i32>,
    pub latency_ms: i32,
    pub overhead_us: i32,
    pub prompt_tokens: Option<i32>,
    pub completion_tokens: Option<i32>,
    pub total_tokens: Option<i32>,
    pub client_ip: Option<String>,
    pub user_agent: Option<String>,
}

/// Inserts a batch in one round trip, one array per column.
///
/// `ON CONFLICT DO NOTHING` makes the statement safe to retry after an
/// ambiguous failure (a connection that dropped after the server committed).
pub async fn insert_batch(db: &PgPool, rows: &[LogRow]) -> sqlx::Result<u64> {
    if rows.is_empty() {
        return Ok(0);
    }

    macro_rules! column {
        ($field:ident) => {
            rows.iter().map(|row| row.$field.clone()).collect::<Vec<_>>()
        };
    }
    let ids = column!(id);
    let created_at = column!(created_at);
    let source = column!(source);
    let channel_id = column!(channel_id);
    let channel_name = column!(channel_name);
    let routing_mode = column!(routing_mode);
    let provider_id = column!(provider_id);
    let provider_name = column!(provider_name);
    let provider_kind = column!(provider_kind);
    let model_requested = column!(model_requested);
    let model_used = column!(model_used);
    let stream = column!(stream);
    let status_code = column!(status_code);
    let error_kind = column!(error_kind);
    let error_message = column!(error_message);
    let finish_reason = column!(finish_reason);
    let attempt_count = column!(attempt_count);
    let attempts = column!(attempts);
    let injection_mode = column!(injection_mode);
    let injected_prompt = column!(injected_prompt);
    let request_preview = column!(request_preview);
    let response_preview = column!(response_preview);
    let request_body = column!(request_body);
    let upstream_body = column!(upstream_body);
    let response_body = column!(response_body);
    let ttft_ms = column!(ttft_ms);
    let latency_ms = column!(latency_ms);
    let overhead_us = column!(overhead_us);
    let prompt_tokens = column!(prompt_tokens);
    let completion_tokens = column!(completion_tokens);
    let total_tokens = column!(total_tokens);
    let client_ip = column!(client_ip);
    let user_agent = column!(user_agent);

    // Arrays with NULL elements are bound with an explicit cast: the macro's
    // parameter check models `text[]` as `[String]`, while the driver encodes
    // `[Option<String>]` as the same array type with nulls.
    let result = sqlx::query!(
        r#"
        INSERT INTO gateway_logs (
            id, created_at, source, channel_id, channel_name, routing_mode,
            provider_id, provider_name, provider_kind, model_requested, model_used,
            stream, status_code, error_kind, error_message, finish_reason,
            attempt_count, attempts, injection_mode, injected_prompt,
            request_preview, response_preview, request_body, upstream_body, response_body,
            ttft_ms, latency_ms, overhead_us, prompt_tokens, completion_tokens, total_tokens,
            client_ip, user_agent
        )
        SELECT
            t.id, t.created_at, t.source, t.channel_id, t.channel_name, t.routing_mode,
            t.provider_id, t.provider_name, t.provider_kind, t.model_requested, t.model_used,
            t.stream, t.status_code, t.error_kind, t.error_message, t.finish_reason,
            t.attempt_count, t.attempts::jsonb, t.injection_mode, t.injected_prompt,
            t.request_preview, t.response_preview,
            t.request_body::jsonb, t.upstream_body::jsonb, t.response_body::jsonb,
            t.ttft_ms, t.latency_ms, t.overhead_us, t.prompt_tokens, t.completion_tokens, t.total_tokens,
            t.client_ip, t.user_agent
        FROM UNNEST(
            $1::uuid[], $2::timestamptz[], $3::text[], $4::uuid[], $5::text[], $6::text[],
            $7::uuid[], $8::text[], $9::text[], $10::text[], $11::text[],
            $12::bool[], $13::int4[], $14::text[], $15::text[], $16::text[],
            $17::int4[], $18::text[], $19::text[], $20::text[],
            $21::text[], $22::text[], $23::text[], $24::text[], $25::text[],
            $26::int4[], $27::int4[], $28::int4[], $29::int4[], $30::int4[], $31::int4[],
            $32::text[], $33::text[]
        ) AS t(
            id, created_at, source, channel_id, channel_name, routing_mode,
            provider_id, provider_name, provider_kind, model_requested, model_used,
            stream, status_code, error_kind, error_message, finish_reason,
            attempt_count, attempts, injection_mode, injected_prompt,
            request_preview, response_preview, request_body, upstream_body, response_body,
            ttft_ms, latency_ms, overhead_us, prompt_tokens, completion_tokens, total_tokens,
            client_ip, user_agent
        )
        ON CONFLICT (id) DO NOTHING
        "#,
        &ids[..],
        &created_at[..],
        &source[..],
        &channel_id[..],
        &channel_name[..],
        &routing_mode[..],
        &provider_id[..] as &[Option<Uuid>],
        &provider_name[..] as &[Option<String>],
        &provider_kind[..] as &[Option<String>],
        &model_requested[..],
        &model_used[..] as &[Option<String>],
        &stream[..],
        &status_code[..],
        &error_kind[..] as &[Option<String>],
        &error_message[..] as &[Option<String>],
        &finish_reason[..] as &[Option<String>],
        &attempt_count[..],
        &attempts[..],
        &injection_mode[..] as &[Option<String>],
        &injected_prompt[..] as &[Option<String>],
        &request_preview[..] as &[Option<String>],
        &response_preview[..] as &[Option<String>],
        &request_body[..] as &[Option<String>],
        &upstream_body[..] as &[Option<String>],
        &response_body[..] as &[Option<String>],
        &ttft_ms[..] as &[Option<i32>],
        &latency_ms[..],
        &overhead_us[..],
        &prompt_tokens[..] as &[Option<i32>],
        &completion_tokens[..] as &[Option<i32>],
        &total_tokens[..] as &[Option<i32>],
        &client_ip[..] as &[Option<String>],
        &user_agent[..] as &[Option<String>],
    )
    .execute(db)
    .await?;
    Ok(result.rows_affected())
}

/// A row of the audit table, without the large payload columns.
#[derive(Debug, Serialize)]
pub struct LogSummary {
    pub id: Uuid,
    pub created_at: DateTime<Utc>,
    pub source: String,
    pub channel_id: Uuid,
    pub channel_name: String,
    pub routing_mode: String,
    pub provider_id: Option<Uuid>,
    pub provider_name: Option<String>,
    pub provider_kind: Option<String>,
    pub model_requested: String,
    pub model_used: Option<String>,
    pub stream: bool,
    pub status_code: i32,
    pub error_kind: Option<String>,
    pub error_message: Option<String>,
    pub finish_reason: Option<String>,
    pub attempt_count: i32,
    pub request_preview: Option<String>,
    pub response_preview: Option<String>,
    pub ttft_ms: Option<i32>,
    pub latency_ms: i32,
    pub overhead_us: i32,
    pub prompt_tokens: Option<i32>,
    pub completion_tokens: Option<i32>,
    pub total_tokens: Option<i32>,
}

#[derive(Debug, Serialize)]
pub struct LogDetail {
    pub id: Uuid,
    pub created_at: DateTime<Utc>,
    pub source: String,
    pub channel_id: Uuid,
    pub channel_name: String,
    pub routing_mode: String,
    pub provider_id: Option<Uuid>,
    pub provider_name: Option<String>,
    pub provider_kind: Option<String>,
    pub model_requested: String,
    pub model_used: Option<String>,
    pub stream: bool,
    pub status_code: i32,
    pub error_kind: Option<String>,
    pub error_message: Option<String>,
    pub finish_reason: Option<String>,
    pub attempt_count: i32,
    pub attempts: Value,
    pub injection_mode: Option<String>,
    pub injected_prompt: Option<String>,
    pub request_preview: Option<String>,
    pub response_preview: Option<String>,
    pub request_body: Option<Value>,
    pub upstream_body: Option<Value>,
    pub response_body: Option<Value>,
    pub ttft_ms: Option<i32>,
    pub latency_ms: i32,
    pub overhead_us: i32,
    pub prompt_tokens: Option<i32>,
    pub completion_tokens: Option<i32>,
    pub total_tokens: Option<i32>,
    pub client_ip: Option<String>,
    pub user_agent: Option<String>,
}

/// Every filter is optional; `None` means "do not filter on this".
#[derive(Debug, Default)]
pub struct LogFilter {
    pub channel_id: Option<Uuid>,
    pub provider_id: Option<Uuid>,
    pub source: Option<String>,
    /// `ok`, `error`, `cancelled` or `failover`.
    pub outcome: Option<String>,
    pub from: Option<DateTime<Utc>>,
    pub to: Option<DateTime<Utc>>,
    /// An `ILIKE` pattern, already escaped (see [`super::contains_pattern`]).
    pub pattern: Option<String>,
    /// An exact request id.
    pub id: Option<Uuid>,
}

pub async fn search(db: &PgPool, filter: &LogFilter, limit: i64, offset: i64) -> sqlx::Result<Vec<LogSummary>> {
    sqlx::query_as!(
        LogSummary,
        r#"
        SELECT id, created_at, source, channel_id, channel_name, routing_mode,
               provider_id, provider_name, provider_kind, model_requested, model_used,
               stream, status_code, error_kind, error_message, finish_reason, attempt_count,
               request_preview, response_preview, ttft_ms, latency_ms, overhead_us,
               prompt_tokens, completion_tokens, total_tokens
        FROM gateway_logs
        WHERE ($1::uuid IS NULL OR channel_id = $1)
          AND ($2::uuid IS NULL OR provider_id = $2)
          AND ($3::text IS NULL OR source = $3)
          AND ($4::text IS NULL
               OR ($4 = 'ok' AND status_code < 400)
               OR ($4 = 'error' AND status_code >= 400 AND status_code <> 499)
               OR ($4 = 'cancelled' AND status_code = 499)
               OR ($4 = 'failover' AND attempt_count > 1))
          AND ($5::timestamptz IS NULL OR created_at >= $5)
          AND ($6::timestamptz IS NULL OR created_at < $6)
          AND ($7::text IS NULL
               OR request_preview ILIKE $7 OR response_preview ILIKE $7 OR error_message ILIKE $7
               OR model_requested ILIKE $7 OR model_used ILIKE $7
               OR channel_name ILIKE $7 OR provider_name ILIKE $7)
          AND ($8::uuid IS NULL OR id = $8)
        ORDER BY created_at DESC, id DESC
        LIMIT $9 OFFSET $10
        "#,
        filter.channel_id,
        filter.provider_id,
        filter.source,
        filter.outcome,
        filter.from,
        filter.to,
        filter.pattern,
        filter.id,
        limit,
        offset
    )
    .fetch_all(db)
    .await
}

/// Counts matches, but stops at `cap`: an exact count over millions of rows
/// would cost far more than the page it annotates.
pub async fn count(db: &PgPool, filter: &LogFilter, cap: i64) -> sqlx::Result<i64> {
    sqlx::query_scalar!(
        r#"
        SELECT count(*) AS "count!"
        FROM (
            SELECT 1 AS one
            FROM gateway_logs
            WHERE ($1::uuid IS NULL OR channel_id = $1)
              AND ($2::uuid IS NULL OR provider_id = $2)
              AND ($3::text IS NULL OR source = $3)
              AND ($4::text IS NULL
                   OR ($4 = 'ok' AND status_code < 400)
                   OR ($4 = 'error' AND status_code >= 400 AND status_code <> 499)
                   OR ($4 = 'cancelled' AND status_code = 499)
                   OR ($4 = 'failover' AND attempt_count > 1))
              AND ($5::timestamptz IS NULL OR created_at >= $5)
              AND ($6::timestamptz IS NULL OR created_at < $6)
              AND ($7::text IS NULL
                   OR request_preview ILIKE $7 OR response_preview ILIKE $7 OR error_message ILIKE $7
                   OR model_requested ILIKE $7 OR model_used ILIKE $7
                   OR channel_name ILIKE $7 OR provider_name ILIKE $7)
              AND ($8::uuid IS NULL OR id = $8)
            LIMIT $9
        ) AS capped
        "#,
        filter.channel_id,
        filter.provider_id,
        filter.source,
        filter.outcome,
        filter.from,
        filter.to,
        filter.pattern,
        filter.id,
        cap
    )
    .fetch_one(db)
    .await
}

pub async fn get(db: &PgPool, id: Uuid) -> sqlx::Result<Option<LogDetail>> {
    sqlx::query_as!(
        LogDetail,
        r#"
        SELECT id, created_at, source, channel_id, channel_name, routing_mode,
               provider_id, provider_name, provider_kind, model_requested, model_used,
               stream, status_code, error_kind, error_message, finish_reason,
               attempt_count, attempts, injection_mode, injected_prompt,
               request_preview, response_preview, request_body, upstream_body, response_body,
               ttft_ms, latency_ms, overhead_us, prompt_tokens, completion_tokens, total_tokens,
               client_ip, user_agent
        FROM gateway_logs
        WHERE id = $1
        "#,
        id
    )
    .fetch_optional(db)
    .await
}

/// Deletes up to `limit` rows older than `cutoff` and returns how many went.
/// Called in a loop so that retention never holds one long transaction.
pub async fn delete_older_than(db: &PgPool, cutoff: DateTime<Utc>, limit: i64) -> sqlx::Result<u64> {
    let result = sqlx::query!(
        r#"
        DELETE FROM gateway_logs
        WHERE id IN (
            SELECT id FROM gateway_logs WHERE created_at < $1 ORDER BY created_at LIMIT $2
        )
        "#,
        cutoff,
        limit
    )
    .execute(db)
    .await?;
    Ok(result.rows_affected())
}
