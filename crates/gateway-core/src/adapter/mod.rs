//! Provider adapters: translation between the canonical chat format and each
//! vendor's native API.
//!
//! Adapters are pure. They build a description of an HTTP request and
//! interpret the bytes that come back, but never touch the network — the
//! server owns timeouts, failover and connection reuse in one place, and the
//! translation logic can be tested with plain values.

mod anthropic;
mod gemini;
mod openai;

use std::fmt;

use bytes::Bytes;
use http::Method;
use http::header::{ACCEPT, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};
use serde_json::Value;

use crate::model::{ChatChunk, ChatRequest, ChatResponse, ProviderKind, Usage};
use crate::sse::SseEvent;

pub use anthropic::AnthropicAdapter;
pub use gemini::GeminiAdapter;
pub use openai::OpenAiCompatAdapter;

/// Where one attempt is headed.
#[derive(Clone, Copy, Debug)]
pub struct ProviderTarget<'a> {
    pub kind: ProviderKind,
    /// Resolved base URL without a trailing slash.
    pub base_url: &'a str,
    pub api_key: &'a str,
    /// The model id to send upstream.
    pub model: &'a str,
}

/// An HTTP request for the server to execute.
#[derive(Clone, Debug)]
pub struct UpstreamRequest {
    pub method: Method,
    pub url: String,
    pub headers: HeaderMap,
    pub body: Option<Bytes>,
}

/// An error reported by a provider, in the provider's own words.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UpstreamError {
    pub message: String,
    /// Vendor error class, e.g. `rate_limit_error` or `RESOURCE_EXHAUSTED`.
    pub kind: Option<String>,
    pub code: Option<String>,
}

impl fmt::Display for UpstreamError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.kind {
            Some(kind) => write!(f, "{}: {}", kind, self.message),
            None => f.write_str(&self.message),
        }
    }
}

impl UpstreamError {
    pub fn message(message: impl Into<String>) -> Self {
        Self { message: message.into(), kind: None, code: None }
    }

    /// Extracts an error from the value of a JSON `error` field, in any of the
    /// shapes vendors use: an object, or a bare string.
    pub fn from_value(error: &Value) -> Self {
        match error {
            Value::String(text) => Self::message(text.clone()),
            Value::Object(fields) => {
                let text = |key: &str| match fields.get(key) {
                    Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
                    Some(Value::Number(n)) => Some(n.to_string()),
                    _ => None,
                };
                Self {
                    message: text("message")
                        .or_else(|| text("msg"))
                        .unwrap_or_else(|| truncate(&error.to_string(), MAX_ERROR_LEN)),
                    kind: text("type").or_else(|| text("status")),
                    code: text("code"),
                }
            }
            other => Self::message(truncate(&other.to_string(), MAX_ERROR_LEN)),
        }
    }

    /// Best-effort parse of an error response body.
    pub fn from_body(status: u16, body: &[u8]) -> Self {
        if let Ok(value) = serde_json::from_slice::<Value>(body) {
            if let Some(error) = value.get("error") {
                return Self::from_value(error);
            }
            for key in ["message", "detail", "error_description", "msg"] {
                match value.get(key) {
                    Some(Value::String(text)) if !text.is_empty() => return Self::message(text.clone()),
                    Some(detail @ (Value::Object(_) | Value::Array(_))) => {
                        return Self::message(truncate(&detail.to_string(), MAX_ERROR_LEN));
                    }
                    _ => {}
                }
            }
        }
        let text = String::from_utf8_lossy(body);
        let text = text.trim();
        if text.is_empty() {
            Self::message(format!("upstream returned HTTP {status} with an empty body"))
        } else {
            Self::message(truncate(text, MAX_ERROR_LEN))
        }
    }
}

const MAX_ERROR_LEN: usize = 600;

/// Shortens `text` to at most `max` characters, on a character boundary.
pub fn truncate(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((cut, _)) => format!("{}…", &text[..cut]),
        None => text.to_owned(),
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AdapterError {
    /// The request uses a feature this provider cannot express. The route is
    /// skipped; another provider may still be able to serve it.
    #[error("{provider} cannot serve this request: {reason}")]
    Unsupported { provider: &'static str, reason: String },
    #[error("failed to encode the upstream request: {0}")]
    Encode(#[source] serde_json::Error),
    #[error("provider credential contains characters that are not valid in an HTTP header")]
    InvalidCredential,
    /// The provider answered 2xx but the body was not a usable completion.
    #[error("upstream returned a malformed response: {0}")]
    Decode(String),
    /// The provider answered 2xx with an error payload.
    #[error("{0}")]
    Upstream(UpstreamError),
}

/// What a provider's stream means in canonical terms.
#[derive(Clone, Debug, PartialEq)]
pub enum StreamEvent {
    /// Forward to the client.
    Chunk(ChatChunk),
    /// Token accounting. Kept out of [`StreamEvent::Chunk`] so the server can
    /// decide whether this client asked to see it.
    Usage(Usage),
    /// The generation completed normally.
    Done,
    /// The provider reported a failure in-band.
    Error(UpstreamError),
}

/// Per-stream translation state. One instance lives for one upstream response.
pub trait StreamTranslator: Send {
    /// Translates one upstream SSE event into zero or more canonical events.
    fn on_event(&mut self, event: &SseEvent, out: &mut Vec<StreamEvent>);

    /// The upstream connection closed. Emits [`StreamEvent::Done`] only if the
    /// generation had actually finished; a stream that simply stops is left
    /// for the server to report as truncated.
    fn on_end(&mut self, out: &mut Vec<StreamEvent>);
}

/// Translation to and from one vendor wire format.
pub trait ProviderAdapter: Send + Sync + fmt::Debug {
    /// Builds the chat request. `stream` is passed separately from
    /// `request.stream` because the gateway, not the client payload, is the
    /// authority on how the response will be consumed.
    fn chat_request(
        &self,
        target: &ProviderTarget<'_>,
        request: &ChatRequest,
        stream: bool,
    ) -> Result<UpstreamRequest, AdapterError>;

    /// Interprets a 2xx non-streaming response body.
    fn parse_chat_response(&self, target: &ProviderTarget<'_>, body: &[u8]) -> Result<ChatResponse, AdapterError>;

    /// Creates the state machine for one 2xx streaming response.
    fn stream_translator(&self, target: &ProviderTarget<'_>) -> Box<dyn StreamTranslator>;

    /// Interprets a non-2xx response body.
    fn parse_error(&self, status: u16, body: &[u8]) -> UpstreamError {
        UpstreamError::from_body(status, body)
    }

    /// A cheap authenticated request that proves the credential works.
    fn probe_request(&self, target: &ProviderTarget<'_>) -> Result<UpstreamRequest, AdapterError> {
        self.models_request(target)
    }

    /// Lists the models available to the credential.
    fn models_request(&self, target: &ProviderTarget<'_>) -> Result<UpstreamRequest, AdapterError>;

    fn parse_models(&self, body: &[u8]) -> Result<Vec<String>, AdapterError>;
}

/// The adapter for a provider kind. Adapters are stateless, so one static
/// instance per wire format serves every request.
pub fn adapter_for(kind: ProviderKind) -> &'static dyn ProviderAdapter {
    static OPENAI: OpenAiCompatAdapter = OpenAiCompatAdapter;
    static ANTHROPIC: AnthropicAdapter = AnthropicAdapter;
    static GEMINI: GeminiAdapter = GeminiAdapter;

    match kind {
        ProviderKind::Anthropic => &ANTHROPIC,
        ProviderKind::Gemini => &GEMINI,
        ProviderKind::OpenAi | ProviderKind::OpenRouter | ProviderKind::OmniRouter | ProviderKind::Custom => &OPENAI,
    }
}

// ---------------------------------------------------------------------------
// Helpers shared by the adapters
// ---------------------------------------------------------------------------

const APPLICATION_JSON: HeaderValue = HeaderValue::from_static("application/json");
const EVENT_STREAM: HeaderValue = HeaderValue::from_static("text/event-stream");

/// A header carrying a credential: validated, and flagged so it is redacted
/// from debug output and never indexed by HTTP/2 header compression.
fn secret_header(value: &str) -> Result<HeaderValue, AdapterError> {
    let mut header = HeaderValue::from_str(value).map_err(|_| AdapterError::InvalidCredential)?;
    header.set_sensitive(true);
    Ok(header)
}

fn json_headers(stream: bool) -> HeaderMap {
    let mut headers = HeaderMap::with_capacity(4);
    headers.insert(CONTENT_TYPE, APPLICATION_JSON);
    headers.insert(ACCEPT, if stream { EVENT_STREAM } else { APPLICATION_JSON });
    headers
}

fn post_json<T: serde::Serialize>(
    url: String,
    mut headers: HeaderMap,
    auth: (HeaderName, HeaderValue),
    body: &T,
) -> Result<UpstreamRequest, AdapterError> {
    headers.insert(auth.0, auth.1);
    let body = serde_json::to_vec(body).map_err(AdapterError::Encode)?;
    Ok(UpstreamRequest { method: Method::POST, url, headers, body: Some(Bytes::from(body)) })
}

fn get(url: String, auth: (HeaderName, HeaderValue)) -> UpstreamRequest {
    let mut headers = HeaderMap::with_capacity(2);
    headers.insert(ACCEPT, APPLICATION_JSON);
    headers.insert(auth.0, auth.1);
    UpstreamRequest { method: Method::GET, url, headers, body: None }
}

/// Splits a `data:` URL into its media type and base64 payload.
fn parse_data_url(url: &str) -> Option<(&str, &str)> {
    let rest = url.strip_prefix("data:")?;
    let (meta, payload) = rest.split_once(',')?;
    let media_type = meta.strip_suffix(";base64")?;
    let media_type = media_type.split(';').next().unwrap_or(media_type);
    (!media_type.is_empty() && !payload.is_empty()).then_some((media_type, payload))
}

/// Parses tool-call arguments into the JSON object that Anthropic and Gemini
/// require. Models occasionally emit an empty string or a bare scalar; neither
/// should fail the whole request.
fn arguments_object(arguments: Option<&str>) -> Value {
    match arguments.map(str::trim).filter(|a| !a.is_empty()).map(serde_json::from_str::<Value>) {
        Some(Ok(object @ Value::Object(_))) => object,
        Some(Ok(other)) => serde_json::json!({ "value": other }),
        Some(Err(_)) | None => Value::Object(serde_json::Map::new()),
    }
}

fn now_unix() -> i64 {
    chrono::Utc::now().timestamp()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn upstream_errors_are_read_from_every_common_shape() {
        let openai =
            br#"{"error":{"message":"Rate limit reached","type":"rate_limit_error","code":"rate_limit_exceeded"}}"#;
        let error = UpstreamError::from_body(429, openai);
        assert_eq!(error.message, "Rate limit reached");
        assert_eq!(error.kind.as_deref(), Some("rate_limit_error"));
        assert_eq!(error.code.as_deref(), Some("rate_limit_exceeded"));

        let gemini = br#"{"error":{"code":429,"message":"Quota exceeded","status":"RESOURCE_EXHAUSTED"}}"#;
        let error = UpstreamError::from_body(429, gemini);
        assert_eq!(error.message, "Quota exceeded");
        assert_eq!(error.kind.as_deref(), Some("RESOURCE_EXHAUSTED"));
        assert_eq!(error.code.as_deref(), Some("429"));

        assert_eq!(UpstreamError::from_body(400, br#"{"error":"bad model"}"#).message, "bad model");
        assert_eq!(UpstreamError::from_body(422, br#"{"detail":"missing field"}"#).message, "missing field");
        assert_eq!(UpstreamError::from_body(502, b"<html>Bad Gateway</html>").message, "<html>Bad Gateway</html>");
        assert!(UpstreamError::from_body(503, b"").message.contains("503"));
    }

    #[test]
    fn long_error_bodies_are_truncated_on_a_character_boundary() {
        let body = "é".repeat(5000);
        let error = UpstreamError::from_body(500, body.as_bytes());
        assert_eq!(error.message.chars().count(), MAX_ERROR_LEN + 1);
        assert!(error.message.ends_with('…'));
    }

    #[test]
    fn data_urls_are_split_into_media_type_and_payload() {
        assert_eq!(parse_data_url("data:image/png;base64,iVBORw0K"), Some(("image/png", "iVBORw0K")));
        assert_eq!(parse_data_url("data:image/jpeg;charset=x;base64,AAAA"), Some(("image/jpeg", "AAAA")));
        assert_eq!(parse_data_url("data:text/plain,hello"), None, "not base64");
        assert_eq!(parse_data_url("https://example.com/a.png"), None);
        assert_eq!(parse_data_url("data:;base64,AAAA"), None);
    }

    #[test]
    fn tool_arguments_always_become_an_object() {
        assert_eq!(arguments_object(Some(r#"{"city":"Oslo"}"#)), json!({"city": "Oslo"}));
        assert_eq!(arguments_object(Some("")), json!({}));
        assert_eq!(arguments_object(Some("   ")), json!({}));
        assert_eq!(arguments_object(None), json!({}));
        assert_eq!(arguments_object(Some("{not json")), json!({}));
        assert_eq!(arguments_object(Some("[1,2]")), json!({"value": [1, 2]}));
    }

    #[test]
    fn credentials_with_control_characters_are_rejected() {
        assert!(secret_header("Bearer sk-ok").unwrap().is_sensitive());
        assert!(matches!(secret_header("Bearer sk-\nevil: 1"), Err(AdapterError::InvalidCredential)));
    }

    #[test]
    fn every_kind_has_an_adapter() {
        for kind in ProviderKind::ALL {
            let adapter = adapter_for(kind);
            let target = ProviderTarget { kind, base_url: "https://example.test/v1", api_key: "k", model: "m" };
            assert!(adapter.models_request(&target).is_ok(), "{kind}");
        }
    }
}
