//! The audit log: search and inspection.

use axum::Json;
use axum::extract::State;
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use super::extract::{ApiPath, ApiQuery};
use crate::db::contains_pattern;
use crate::db::logs::{self, LogDetail, LogFilter};
use crate::error::{ApiError, ApiResult, Validation};
use crate::state::AppState;

const DEFAULT_PAGE: i64 = 50;
const MAX_PAGE: i64 = 200;
/// Totals are exact up to this many matches and reported as "more" beyond.
const COUNT_CAP: i64 = 10_000;
const MAX_QUERY_CHARS: usize = 200;

#[derive(Deserialize)]
pub struct LogQuery {
    channel_id: Option<Uuid>,
    provider_id: Option<Uuid>,
    /// `api` or `playground`.
    source: Option<String>,
    /// `ok`, `error`, `cancelled` or `failover`.
    outcome: Option<String>,
    from: Option<DateTime<Utc>>,
    to: Option<DateTime<Utc>>,
    /// Free text, matched against previews, errors, models and names — or a
    /// request id, matched exactly.
    q: Option<String>,
    limit: Option<i64>,
    offset: Option<i64>,
}

pub async fn search(
    State(state): State<AppState>,
    ApiQuery(query): ApiQuery<LogQuery>,
) -> ApiResult<Json<serde_json::Value>> {
    let source = query.source.filter(|source| !source.is_empty());
    let outcome = query.outcome.filter(|outcome| !outcome.is_empty());
    let text = query.q.as_deref().map(str::trim).filter(|text| !text.is_empty());

    let mut validation = Validation::new();
    validation.check(
        source.as_deref().is_none_or(|source| matches!(source, "api" | "playground")),
        "source",
        "must be api or playground",
    );
    validation.check(
        outcome.as_deref().is_none_or(|outcome| matches!(outcome, "ok" | "error" | "cancelled" | "failover")),
        "outcome",
        "must be ok, error, cancelled or failover",
    );
    validation.check(
        text.is_none_or(|text| text.chars().count() <= MAX_QUERY_CHARS),
        "q",
        "must be at most 200 characters",
    );
    validation.finish()?;

    let limit = query.limit.unwrap_or(DEFAULT_PAGE).clamp(1, MAX_PAGE);
    let offset = query.offset.unwrap_or(0).max(0);

    // A pasted request id is looked up by primary key rather than scanned for.
    let id = text.and_then(|text| Uuid::parse_str(text).ok());
    let filter = LogFilter {
        channel_id: query.channel_id,
        provider_id: query.provider_id,
        source,
        outcome,
        from: query.from,
        to: query.to,
        pattern: if id.is_some() { None } else { text.map(contains_pattern) },
        id,
    };

    let (rows, matched) =
        tokio::try_join!(logs::search(&state.db, &filter, limit, offset), logs::count(&state.db, &filter, COUNT_CAP))?;
    Ok(Json(json!({
        "data": rows,
        "total": matched,
        // `total` stopped counting here; there may be more.
        "total_capped": matched >= COUNT_CAP,
        "limit": limit,
        "offset": offset,
    })))
}

pub async fn get(State(state): State<AppState>, ApiPath(id): ApiPath<Uuid>) -> ApiResult<Json<LogDetail>> {
    logs::get(&state.db, id).await?.map(Json).ok_or_else(|| ApiError::not_found("Log entry"))
}
