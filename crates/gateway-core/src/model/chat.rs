//! The canonical chat-completion types.
//!
//! The canonical format *is* the OpenAI chat-completions wire format: it is
//! what clients speak to the gateway and what every adapter translates to and
//! from. Two rules shape these types:
//!
//! 1. **Nothing is lost in transit.** Every level carries an `extra` map that
//!    collects fields this crate does not model (`seed`, `logprobs`,
//!    `cache_control`, vendor extensions, ...). A request forwarded to an
//!    OpenAI-compatible upstream therefore round-trips byte-for-byte in
//!    meaning, even for parameters invented after this code was written.
//! 2. **Be strict with clients, lenient with upstreams.** Request types reject
//!    malformed input with a 400. Response types tolerate the small ways that
//!    "OpenAI-compatible" servers disagree with OpenAI (null ids, numeric
//!    strings, tool arguments sent as objects).

use std::borrow::Cow;

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

/// Fields the gateway does not interpret but must carry through.
pub type Extra = Map<String, Value>;

// ---------------------------------------------------------------------------
// Requests
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    System,
    /// OpenAI's replacement for `system` on reasoning models. Treated as a
    /// system prompt everywhere in the gateway.
    Developer,
    User,
    Assistant,
    Tool,
    /// Legacy pre-tools function result.
    Function,
}

impl Role {
    pub fn is_system_like(self) -> bool {
        matches!(self, Self::System | Self::Developer)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Developer => "developer",
            Self::User => "user",
            Self::Assistant => "assistant",
            Self::Tool => "tool",
            Self::Function => "function",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChatRequest {
    /// May be empty: a channel route can pin the upstream model itself.
    #[serde(default)]
    pub model: String,
    pub messages: Vec<ChatMessage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream_options: Option<StreamOptions>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub top_p: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_completion_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop: Option<StopSequences>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<Vec<ToolDefinition>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_choice: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parallel_tool_calls: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_format: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    #[serde(flatten)]
    pub extra: Extra,
}

impl ChatRequest {
    pub fn wants_stream(&self) -> bool {
        self.stream.unwrap_or(false)
    }

    /// Whether the client asked for the trailing usage chunk on a stream.
    pub fn wants_stream_usage(&self) -> bool {
        self.stream_options.as_ref().and_then(|o| o.include_usage).unwrap_or(false)
    }

    /// The output cap, whichever of the two spellings the client used.
    pub fn output_token_limit(&self) -> Option<u64> {
        self.max_completion_tokens.or(self.max_tokens)
    }

    /// Text of the most recent user turn, for log previews.
    pub fn last_user_text(&self) -> Option<Cow<'_, str>> {
        self.messages.iter().rev().find(|m| m.role == Role::User).map(ChatMessage::text).filter(|t| !t.is_empty())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StreamOptions {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_usage: Option<bool>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum StopSequences {
    One(String),
    Many(Vec<String>),
}

impl StopSequences {
    pub fn to_vec(&self) -> Vec<String> {
        match self {
            Self::One(s) => vec![s.clone()],
            Self::Many(v) => v.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: Role,
    /// Always serialised, as `null` when absent: several OpenAI-compatible
    /// servers index `message["content"]` unconditionally and fail on
    /// assistant tool-call turns if the key is missing.
    #[serde(default)]
    pub content: Option<MessageContent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<Vec<ToolCall>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(flatten)]
    pub extra: Extra,
}

impl ChatMessage {
    pub fn new(role: Role, text: impl Into<String>) -> Self {
        Self {
            role,
            content: Some(MessageContent::Text(text.into())),
            name: None,
            tool_calls: None,
            tool_call_id: None,
            extra: Extra::new(),
        }
    }

    pub fn system(text: impl Into<String>) -> Self {
        Self::new(Role::System, text)
    }

    pub fn user(text: impl Into<String>) -> Self {
        Self::new(Role::User, text)
    }

    /// All text in the message, with multi-part content joined by newlines.
    pub fn text(&self) -> Cow<'_, str> {
        self.content.as_ref().map_or(Cow::Borrowed(""), MessageContent::text)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum MessageContent {
    Text(String),
    Parts(Vec<ContentPart>),
}

impl MessageContent {
    pub fn text(&self) -> Cow<'_, str> {
        match self {
            Self::Text(text) => Cow::Borrowed(text.as_str()),
            Self::Parts(parts) => {
                let mut texts = parts.iter().filter_map(|p| p.text.as_deref()).filter(|t| !t.is_empty());
                match (texts.next(), texts.next()) {
                    (None, _) => Cow::Borrowed(""),
                    (Some(only), None) => Cow::Borrowed(only),
                    (Some(first), Some(second)) => {
                        let mut joined = String::with_capacity(first.len() + second.len() + 1);
                        joined.push_str(first);
                        joined.push('\n');
                        joined.push_str(second);
                        for rest in texts {
                            joined.push('\n');
                            joined.push_str(rest);
                        }
                        Cow::Owned(joined)
                    }
                }
            }
        }
    }
}

/// One element of multi-part message content.
///
/// Modelled as an open struct rather than an enum so that part types the
/// gateway has never heard of (`input_audio`, `file`, ...) still pass through
/// to upstreams that understand them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ContentPart {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_url: Option<ImageRef>,
    #[serde(flatten)]
    pub extra: Extra,
}

impl ContentPart {
    pub fn text(text: impl Into<String>) -> Self {
        Self { kind: "text".to_owned(), text: Some(text.into()), image_url: None, extra: Extra::new() }
    }
}

/// `image_url` is an object in the OpenAI schema, but a bare string is common
/// enough in the wild to be worth accepting.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ImageRef {
    Url(String),
    Object(ImageUrl),
}

impl ImageRef {
    pub fn url(&self) -> &str {
        match self {
            Self::Url(url) => url,
            Self::Object(image) => &image.url,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ImageUrl {
    pub url: String,
    #[serde(flatten)]
    pub extra: Extra,
}

/// A tool call, in all three places it appears: request history, a complete
/// response, and a streaming delta (where every field but `index` is partial).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub function: Option<FunctionCall>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FunctionCall {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// JSON-encoded arguments. Upstreams that send an object instead of a
    /// string are normalised on the way in.
    #[serde(default, deserialize_with = "lenient_arguments", skip_serializing_if = "Option::is_none")]
    pub arguments: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolDefinition {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub function: Option<FunctionDefinition>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FunctionDefinition {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// JSON Schema for the arguments.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parameters: Option<Value>,
    #[serde(flatten)]
    pub extra: Extra,
}

// ---------------------------------------------------------------------------
// Responses
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    #[serde(default, deserialize_with = "lenient_u64")]
    pub prompt_tokens: u64,
    #[serde(default, deserialize_with = "lenient_u64")]
    pub completion_tokens: u64,
    #[serde(default, deserialize_with = "lenient_u64")]
    pub total_tokens: u64,
    #[serde(flatten)]
    pub extra: Extra,
}

impl Usage {
    pub fn new(prompt_tokens: u64, completion_tokens: u64) -> Self {
        Self {
            prompt_tokens,
            completion_tokens,
            total_tokens: prompt_tokens.saturating_add(completion_tokens),
            extra: Extra::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChatResponse {
    #[serde(default, deserialize_with = "lenient_string")]
    pub id: String,
    #[serde(default = "completion_object", deserialize_with = "lenient_string")]
    pub object: String,
    #[serde(default, deserialize_with = "lenient_i64")]
    pub created: i64,
    #[serde(default, deserialize_with = "lenient_string")]
    pub model: String,
    #[serde(default)]
    pub choices: Vec<Choice>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<Usage>,
    #[serde(flatten)]
    pub extra: Extra,
}

impl ChatResponse {
    /// Text of the first choice, for log previews.
    pub fn first_text(&self) -> Cow<'_, str> {
        self.choices.first().and_then(|c| c.message.content.as_ref()).map_or(Cow::Borrowed(""), MessageContent::text)
    }

    pub fn first_finish_reason(&self) -> Option<&str> {
        self.choices.first().and_then(|c| c.finish_reason.as_deref())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Choice {
    #[serde(default)]
    pub index: u32,
    pub message: ResponseMessage,
    #[serde(default)]
    pub finish_reason: Option<String>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ResponseMessage {
    #[serde(default = "assistant_role", deserialize_with = "lenient_string")]
    pub role: String,
    /// Serialised even when `null`; clients read this key unconditionally.
    #[serde(default)]
    pub content: Option<MessageContent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<Vec<ToolCall>>,
    #[serde(flatten)]
    pub extra: Extra,
}

impl Default for ResponseMessage {
    fn default() -> Self {
        Self { role: assistant_role(), content: None, tool_calls: None, extra: Extra::new() }
    }
}

// ---------------------------------------------------------------------------
// Streaming
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChatChunk {
    #[serde(default, deserialize_with = "lenient_string")]
    pub id: String,
    #[serde(default = "chunk_object", deserialize_with = "lenient_string")]
    pub object: String,
    #[serde(default, deserialize_with = "lenient_i64")]
    pub created: i64,
    #[serde(default, deserialize_with = "lenient_string")]
    pub model: String,
    #[serde(default)]
    pub choices: Vec<ChunkChoice>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<Usage>,
    #[serde(flatten)]
    pub extra: Extra,
}

impl ChatChunk {
    /// A chunk with a single choice at index 0.
    pub fn single(id: &str, model: &str, created: i64, delta: Delta, finish_reason: Option<String>) -> Self {
        Self {
            id: id.to_owned(),
            object: chunk_object(),
            created,
            model: model.to_owned(),
            choices: vec![ChunkChoice { index: 0, delta, finish_reason, extra: Extra::new() }],
            usage: None,
            extra: Extra::new(),
        }
    }

    /// The trailing `choices: []` chunk that carries token usage.
    pub fn usage_only(id: &str, model: &str, created: i64, usage: Usage) -> Self {
        Self {
            id: id.to_owned(),
            object: chunk_object(),
            created,
            model: model.to_owned(),
            choices: Vec::new(),
            usage: Some(usage),
            extra: Extra::new(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ChunkChoice {
    #[serde(default)]
    pub index: u32,
    #[serde(default)]
    pub delta: Delta,
    /// `null` on every chunk but the last, matching OpenAI.
    #[serde(default)]
    pub finish_reason: Option<String>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Delta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<DeltaContent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<Vec<ToolCall>>,
    #[serde(flatten)]
    pub extra: Extra,
}

impl Delta {
    pub fn role(role: &str) -> Self {
        Self { role: Some(role.to_owned()), content: Some(DeltaContent::Text(String::new())), ..Self::default() }
    }

    pub fn text(text: impl Into<String>) -> Self {
        Self { content: Some(DeltaContent::Text(text.into())), ..Self::default() }
    }

    pub fn tool_call(call: ToolCall) -> Self {
        Self { tool_calls: Some(vec![call]), ..Self::default() }
    }

    pub fn reasoning(text: impl Into<String>) -> Self {
        let mut delta = Self::default();
        delta.extra.insert(REASONING_KEY.to_owned(), Value::String(text.into()));
        delta
    }

    /// Reasoning text, under either of the two field names in common use.
    pub fn reasoning_text(&self) -> Option<&str> {
        self.extra
            .get(REASONING_KEY)
            .or_else(|| self.extra.get("reasoning"))
            .and_then(Value::as_str)
            .filter(|t| !t.is_empty())
    }

    /// True when the delta contains model output, as opposed to bookkeeping
    /// such as the opening role marker. Used to stamp time-to-first-token.
    pub fn has_output(&self) -> bool {
        let has_text = matches!(&self.content, Some(DeltaContent::Text(t)) if !t.is_empty())
            || matches!(&self.content, Some(DeltaContent::Other(_)));
        has_text || self.tool_calls.as_ref().is_some_and(|c| !c.is_empty()) || self.reasoning_text().is_some()
    }
}

/// Key under which reasoning / thinking text travels in a delta or message.
pub const REASONING_KEY: &str = "reasoning_content";

/// Delta content is a string in the OpenAI schema; a few providers stream
/// structured content instead, which is passed through untouched.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum DeltaContent {
    Text(String),
    Other(Value),
}

// ---------------------------------------------------------------------------
// Serde helpers
// ---------------------------------------------------------------------------

fn completion_object() -> String {
    "chat.completion".to_owned()
}

fn chunk_object() -> String {
    "chat.completion.chunk".to_owned()
}

fn assistant_role() -> String {
    "assistant".to_owned()
}

fn lenient_u64<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
    Ok(match Option::<Value>::deserialize(deserializer)? {
        Some(Value::Number(n)) => {
            n.as_u64().or_else(|| n.as_f64().map(|f| if f > 0.0 { f as u64 } else { 0 })).unwrap_or(0)
        }
        Some(Value::String(s)) => s.trim().parse().unwrap_or(0),
        _ => 0,
    })
}

fn lenient_i64<'de, D: Deserializer<'de>>(deserializer: D) -> Result<i64, D::Error> {
    Ok(match Option::<Value>::deserialize(deserializer)? {
        Some(Value::Number(n)) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)).unwrap_or(0),
        Some(Value::String(s)) => s.trim().parse().unwrap_or(0),
        _ => 0,
    })
}

fn lenient_string<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    Ok(match Option::<Value>::deserialize(deserializer)? {
        Some(Value::String(s)) => s,
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    })
}

fn lenient_arguments<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    Ok(match Option::<Value>::deserialize(deserializer)? {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s),
        Some(other) => Some(other.to_string()),
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn unknown_request_fields_survive_a_round_trip() {
        let original = json!({
            "model": "gpt-4o",
            "messages": [
                {"role": "system", "content": "be brief"},
                {"role": "user", "content": [
                    {"type": "text", "text": "what is this?", "cache_control": {"type": "ephemeral"}},
                    {"type": "image_url", "image_url": {"url": "https://x/y.png", "detail": "high"}},
                    {"type": "input_audio", "input_audio": {"data": "AAAA", "format": "wav"}}
                ]},
                {"role": "assistant", "content": null, "tool_calls": [
                    {"id": "call_1", "type": "function",
                     "function": {"name": "lookup", "arguments": "{\"q\":1}"},
                     "extra_content": {"google": {"thought_signature": "sig"}}}
                ]},
                {"role": "tool", "tool_call_id": "call_1", "content": "42"}
            ],
            "temperature": 0.2,
            "seed": 7,
            "logit_bias": {"50256": -100},
            "reasoning_effort": "low"
        });

        let request: ChatRequest = serde_json::from_value(original.clone()).unwrap();
        assert_eq!(request.extra.get("seed"), Some(&json!(7)));
        assert_eq!(serde_json::to_value(&request).unwrap(), original);
    }

    #[test]
    fn assistant_tool_call_turns_keep_an_explicit_null_content() {
        let request: ChatRequest = serde_json::from_value(json!({
            "messages": [{"role": "assistant", "tool_calls": []}]
        }))
        .unwrap();
        let out = serde_json::to_value(&request).unwrap();
        assert_eq!(out["messages"][0]["content"], Value::Null);
        assert!(out["messages"][0].as_object().unwrap().contains_key("content"));
    }

    #[test]
    fn unknown_roles_are_rejected() {
        let err = serde_json::from_value::<ChatRequest>(json!({
            "messages": [{"role": "narrator", "content": "x"}]
        }));
        assert!(err.is_err());
    }

    #[test]
    fn message_text_joins_parts_and_ignores_non_text() {
        let message: ChatMessage = serde_json::from_value(json!({
            "role": "user",
            "content": [
                {"type": "text", "text": "one"},
                {"type": "image_url", "image_url": "https://x/y.png"},
                {"type": "text", "text": "two"}
            ]
        }))
        .unwrap();
        assert_eq!(message.text(), "one\ntwo");
    }

    #[test]
    fn last_user_text_skips_trailing_tool_turns() {
        let request: ChatRequest = serde_json::from_value(json!({
            "messages": [
                {"role": "user", "content": "first"},
                {"role": "user", "content": "second"},
                {"role": "assistant", "content": "ok"}
            ]
        }))
        .unwrap();
        assert_eq!(request.last_user_text().as_deref(), Some("second"));
    }

    #[test]
    fn responses_tolerate_sloppy_upstreams() {
        let response: ChatResponse = serde_json::from_value(json!({
            "id": null,
            "created": "1700000000",
            "choices": [{
                "message": {"content": "hi", "tool_calls": [
                    {"function": {"name": "f", "arguments": {"a": 1}}}
                ]},
                "finish_reason": "stop"
            }],
            "usage": {"prompt_tokens": 3.0, "completion_tokens": "4", "total_tokens": null}
        }))
        .unwrap();

        assert_eq!(response.id, "");
        assert_eq!(response.created, 1_700_000_000);
        assert_eq!(response.object, "chat.completion");
        let choice = &response.choices[0];
        assert_eq!(choice.message.role, "assistant");
        let call = &choice.message.tool_calls.as_ref().unwrap()[0];
        assert_eq!(call.function.as_ref().unwrap().arguments.as_deref(), Some("{\"a\":1}"));
        let usage = response.usage.unwrap();
        assert_eq!((usage.prompt_tokens, usage.completion_tokens, usage.total_tokens), (3, 4, 0));
    }

    #[test]
    fn chunk_finish_reason_serialises_as_null_until_the_end() {
        let chunk = ChatChunk::single("id", "m", 1, Delta::text("hi"), None);
        let value = serde_json::to_value(&chunk).unwrap();
        assert_eq!(value["choices"][0]["finish_reason"], Value::Null);
        assert_eq!(value["choices"][0]["delta"], json!({"content": "hi"}));
        assert_eq!(value["object"], "chat.completion.chunk");
    }

    #[test]
    fn only_real_output_counts_towards_first_token() {
        assert!(!Delta::role("assistant").has_output());
        assert!(!Delta::default().has_output());
        assert!(Delta::text("x").has_output());
        assert!(Delta::reasoning("thinking").has_output());
        assert!(Delta::tool_call(ToolCall::default()).has_output());
    }
}
