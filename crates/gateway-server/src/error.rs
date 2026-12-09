//! One error type for every endpoint.
//!
//! The body always has the OpenAI shape — `{"error": {"message", "type",
//! "code", "param"}}` — because that is what `/v1` clients already know how to
//! read. The admin API uses the same envelope and adds per-field messages for
//! form validation.

use std::borrow::Cow;
use std::collections::BTreeMap;

use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use http::header::{CONTENT_TYPE, RETRY_AFTER};
use http::{HeaderValue, StatusCode};
use serde::Serialize;

pub type ApiResult<T> = Result<T, ApiError>;

#[derive(Debug)]
pub struct ApiError {
    pub status: StatusCode,
    /// Broad class, as in OpenAI's `error.type`.
    pub kind: &'static str,
    /// Stable machine-readable identifier.
    pub code: Cow<'static, str>,
    pub message: String,
    pub fields: BTreeMap<&'static str, String>,
    pub retry_after_secs: Option<u64>,
}

#[derive(Serialize)]
struct Envelope<'a> {
    error: Body<'a>,
}

#[derive(Serialize)]
struct Body<'a> {
    message: &'a str,
    #[serde(rename = "type")]
    kind: &'a str,
    param: Option<&'a str>,
    code: &'a str,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    fields: &'a BTreeMap<&'static str, String>,
}

impl ApiError {
    pub fn new(
        status: StatusCode,
        kind: &'static str,
        code: impl Into<Cow<'static, str>>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            status,
            kind,
            code: code.into(),
            message: message.into(),
            fields: BTreeMap::new(),
            retry_after_secs: None,
        }
    }

    pub fn bad_request(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "invalid_request_error", code, message)
    }

    pub fn unauthorized(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(StatusCode::UNAUTHORIZED, "authentication_error", code, message)
    }

    pub fn forbidden(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, "permission_error", code, message)
    }

    pub fn not_found(what: &str) -> Self {
        Self::new(StatusCode::NOT_FOUND, "not_found_error", "not_found", format!("{what} not found"))
    }

    pub fn conflict(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, "invalid_request_error", code, message)
    }

    pub fn too_many_requests(message: impl Into<String>, retry_after_secs: u64) -> Self {
        let mut error = Self::new(StatusCode::TOO_MANY_REQUESTS, "rate_limit_error", "rate_limited", message);
        error.retry_after_secs = Some(retry_after_secs);
        error
    }

    /// A failure whose details belong in the server log, not in a response.
    pub fn internal() -> Self {
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "server_error",
            "internal_error",
            "The gateway hit an internal error. Details are in the server log.",
        )
    }

    /// The serialised body, for callers that need the bytes themselves (the
    /// proxy logs exactly what it sent).
    pub fn body_bytes(&self) -> Bytes {
        let envelope = Envelope {
            error: Body {
                message: &self.message,
                kind: self.kind,
                param: None,
                code: &self.code,
                fields: &self.fields,
            },
        };
        match serde_json::to_vec(&envelope) {
            Ok(body) => Bytes::from(body),
            Err(_) => Bytes::from_static(
                br#"{"error":{"message":"internal error","type":"server_error","param":null,"code":"internal_error"}}"#,
            ),
        }
    }

    /// Response head and body, without committing to a body type.
    pub fn into_parts(self) -> (StatusCode, http::HeaderMap, Bytes) {
        let body = self.body_bytes();
        let mut headers = http::HeaderMap::with_capacity(2);
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        if let Some(seconds) = self.retry_after_secs {
            headers.insert(RETRY_AFTER, HeaderValue::from(seconds));
        }
        (self.status, headers, body)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, headers, body) = self.into_parts();
        (status, headers, body).into_response()
    }
}

impl From<sqlx::Error> for ApiError {
    fn from(error: sqlx::Error) -> Self {
        tracing::error!(%error, "database error while handling a request");
        Self::internal()
    }
}

impl From<anyhow::Error> for ApiError {
    fn from(error: anyhow::Error) -> Self {
        tracing::error!(error = format!("{error:#}"), "internal error while handling a request");
        Self::internal()
    }
}

/// Collects per-field problems so a form can show all of them at once.
#[derive(Debug, Default)]
pub struct Validation {
    fields: BTreeMap<&'static str, String>,
}

impl Validation {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records `message` against `field` unless `ok`. The first message for a
    /// field wins.
    pub fn check(&mut self, ok: bool, field: &'static str, message: impl Into<String>) -> &mut Self {
        if !ok {
            self.fields.entry(field).or_insert_with(|| message.into());
        }
        self
    }

    pub fn finish(self) -> ApiResult<()> {
        if self.fields.is_empty() {
            return Ok(());
        }
        let message =
            self.fields.iter().map(|(field, problem)| format!("{field}: {problem}")).collect::<Vec<_>>().join("; ");
        let mut error =
            ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "invalid_request_error", "validation_failed", message);
        error.fields = self.fields;
        Err(error)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn body(error: &ApiError) -> Value {
        serde_json::from_slice(&error.body_bytes()).unwrap()
    }

    #[test]
    fn errors_have_the_openai_shape() {
        let error = ApiError::unauthorized("invalid_api_key", "Unknown API key.");
        assert_eq!(
            body(&error),
            json!({"error": {"message": "Unknown API key.", "type": "authentication_error", "param": null, "code": "invalid_api_key"}})
        );
    }

    #[test]
    fn rate_limits_carry_retry_after() {
        let (status, headers, _) = ApiError::too_many_requests("Slow down.", 42).into_parts();
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(headers[RETRY_AFTER], "42");
        assert_eq!(headers[CONTENT_TYPE], "application/json");
    }

    #[test]
    fn validation_reports_every_field_once() {
        let mut validation = Validation::new();
        validation
            .check(false, "name", "is required")
            .check(false, "name", "second complaint is ignored")
            .check(true, "kind", "never recorded")
            .check(false, "weight", "must be between 0 and 100");
        let error = validation.finish().unwrap_err();

        assert_eq!(error.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(error.message, "name: is required; weight: must be between 0 and 100");
        assert_eq!(
            body(&error)["error"]["fields"],
            json!({"name": "is required", "weight": "must be between 0 and 100"})
        );
        assert!(Validation::new().finish().is_ok());
    }

    #[test]
    fn internal_errors_do_not_leak_their_cause() {
        let error: ApiError = anyhow::anyhow!("connection to 10.0.0.3:5432 refused").into();
        assert_eq!(error.status, StatusCode::INTERNAL_SERVER_ERROR);
        assert!(!error.message.contains("10.0.0.3"));
    }
}
