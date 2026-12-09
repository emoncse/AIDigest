//! Anthropic Messages API (`POST /v1/messages`).
//!
//! Differences from the canonical format that this adapter bridges:
//!
//! * The system prompt is a top-level field, not a message.
//! * Content is always a list of typed blocks; tool calls and tool results are
//!   blocks inside assistant and user turns rather than separate messages.
//! * `max_tokens` is mandatory.
//! * `temperature` and `top_p` are **not forwarded**. The API version used
//!   here rejects them on every model, and current models rejected them even
//!   before that, so passing them through would turn an ordinary OpenAI-style
//!   request into a guaranteed 400.
//! * Streaming is a sequence of typed events instead of uniform chunks.

use http::HeaderName;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::{
    AdapterError, ProviderAdapter, ProviderTarget, StreamEvent, StreamTranslator, UpstreamError, UpstreamRequest,
    arguments_object, get, json_headers, now_unix, parse_data_url, post_json, secret_header,
};
use crate::model::{
    ChatChunk, ChatMessage, ChatRequest, ChatResponse, Choice, ContentPart, Delta, Extra, FunctionCall, ImageRef,
    MessageContent, REASONING_KEY, ResponseMessage, Role, ToolCall, ToolDefinition, Usage,
};
use crate::sse::SseEvent;

const API_VERSION: &str = "2026-10-21";
const X_API_KEY: HeaderName = HeaderName::from_static("x-api-key");
const ANTHROPIC_VERSION: HeaderName = HeaderName::from_static("anthropic-version");

/// Output caps used when the client names none. OpenAI treats an absent limit
/// as "the model's maximum"; Anthropic requires a number, and thinking counts
/// against it, so a small default would truncate answers that were never asked
/// to be short. Both values fit every current model.
const DEFAULT_MAX_TOKENS: u64 = 16_000;
const DEFAULT_MAX_TOKENS_STREAMING: u64 = 32_000;

const PROVIDER: &str = "Anthropic";

#[derive(Debug)]
pub struct AnthropicAdapter;

fn unsupported(reason: impl Into<String>) -> AdapterError {
    AdapterError::Unsupported { provider: PROVIDER, reason: reason.into() }
}

// ---------------------------------------------------------------------------
// Request translation
// ---------------------------------------------------------------------------

#[derive(Serialize)]
struct MessagesRequest<'a> {
    model: &'a str,
    max_tokens: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    system: Option<String>,
    messages: Vec<WireMessage>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    stop_sequences: Vec<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    stream: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tools: Vec<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_choice: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    output_config: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    metadata: Option<Value>,
}

#[derive(Serialize)]
struct WireMessage {
    role: &'static str,
    content: Vec<Value>,
}

/// Appends blocks to the conversation, merging into the previous turn when the
/// role repeats. This is what folds several consecutive `tool` messages into
/// the single user turn that must answer a multi-tool assistant turn.
fn push_turn(turns: &mut Vec<WireMessage>, role: &'static str, blocks: Vec<Value>) {
    if blocks.is_empty() {
        return;
    }
    match turns.last_mut() {
        Some(last) if last.role == role => last.content.extend(blocks),
        _ => turns.push(WireMessage { role, content: blocks }),
    }
}

fn text_block(text: &str, source: Option<&ContentPart>) -> Option<Value> {
    // The API rejects empty and whitespace-only text blocks.
    if text.trim().is_empty() {
        return None;
    }
    let mut block = Map::new();
    block.insert("type".to_owned(), json!("text"));
    block.insert("text".to_owned(), json!(text));
    // Prompt-caching markers written in the OpenRouter style map directly.
    if let Some(marker) = source.and_then(|part| part.extra.get("cache_control")) {
        block.insert("cache_control".to_owned(), marker.clone());
    }
    Some(Value::Object(block))
}

fn image_block(url: &str) -> Result<Value, AdapterError> {
    if let Some((media_type, data)) = parse_data_url(url) {
        return Ok(json!({
            "type": "image",
            "source": {"type": "base64", "media_type": media_type, "data": data}
        }));
    }
    if url.starts_with("https://") || url.starts_with("http://") {
        return Ok(json!({"type": "image", "source": {"type": "url", "url": url}}));
    }
    Err(unsupported("image_url must be an http(s) URL or a base64 data URL"))
}

fn content_blocks(message: &ChatMessage) -> Result<Vec<Value>, AdapterError> {
    match &message.content {
        None => Ok(Vec::new()),
        Some(MessageContent::Text(text)) => Ok(text_block(text, None).into_iter().collect()),
        Some(MessageContent::Parts(parts)) => {
            let mut blocks = Vec::with_capacity(parts.len());
            for part in parts {
                match part.kind.as_str() {
                    "text" => blocks.extend(text_block(part.text.as_deref().unwrap_or_default(), Some(part))),
                    "image_url" => {
                        let url = part
                            .image_url
                            .as_ref()
                            .map(ImageRef::url)
                            .ok_or_else(|| unsupported("image_url part is missing its url"))?;
                        blocks.push(image_block(url)?);
                    }
                    other => {
                        return Err(unsupported(format!("content part type `{other}` has no equivalent")));
                    }
                }
            }
            Ok(blocks)
        }
    }
}

fn assistant_blocks(message: &ChatMessage) -> Vec<Value> {
    let mut blocks: Vec<Value> = text_block(&message.text(), None).into_iter().collect();
    for (position, call) in message.tool_calls.iter().flatten().enumerate() {
        let Some(function) = &call.function else { continue };
        let Some(name) = function.name.as_deref().filter(|n| !n.is_empty()) else { continue };
        blocks.push(json!({
            "type": "tool_use",
            "id": call.id.clone().unwrap_or_else(|| format!("call_{position}")),
            "name": name,
            "input": arguments_object(function.arguments.as_deref()),
        }));
    }
    blocks
}

fn tool_result_blocks(message: &ChatMessage) -> Vec<Value> {
    let text = message.text();
    match &message.tool_call_id {
        Some(id) => {
            let mut block = Map::new();
            block.insert("type".to_owned(), json!("tool_result"));
            block.insert("tool_use_id".to_owned(), json!(id));
            if !text.trim().is_empty() {
                block.insert("content".to_owned(), json!(text));
            }
            vec![Value::Object(block)]
        }
        // Legacy `function` role: there is no call to attach the result to.
        None => {
            let label = message.name.as_deref().unwrap_or("function");
            text_block(&format!("[{label} result]\n{text}"), None).into_iter().collect()
        }
    }
}

fn convert_tools(tools: &[ToolDefinition]) -> Vec<Value> {
    tools
        .iter()
        .filter(|tool| tool.kind == "function")
        .filter_map(|tool| tool.function.as_ref())
        .map(|function| {
            let mut tool = Map::new();
            tool.insert("name".to_owned(), json!(function.name));
            if let Some(description) = &function.description {
                tool.insert("description".to_owned(), json!(description));
            }
            tool.insert(
                "input_schema".to_owned(),
                function.parameters.clone().unwrap_or_else(|| json!({"type": "object", "properties": {}})),
            );
            Value::Object(tool)
        })
        .collect()
}

/// Maps `tool_choice`. The translation is faithful rather than forgiving:
/// `required` becomes `any` even though the newest models reject forced tool
/// use, because quietly downgrading it to `auto` would break callers that
/// depend on getting a tool call back.
fn convert_tool_choice(choice: Option<&Value>, parallel: Option<bool>) -> Option<Value> {
    let mut mapped = match choice {
        Some(Value::String(mode)) => match mode.as_str() {
            "auto" => Some(json!({"type": "auto"})),
            "none" => Some(json!({"type": "none"})),
            "required" => Some(json!({"type": "any"})),
            _ => None,
        },
        Some(Value::Object(object)) => object
            .get("function")
            .and_then(|function| function.get("name"))
            .and_then(Value::as_str)
            .map(|name| json!({"type": "tool", "name": name})),
        _ => None,
    };

    if parallel == Some(false) {
        let choice = mapped.get_or_insert_with(|| json!({"type": "auto"}));
        let is_none = choice.get("type").and_then(Value::as_str) == Some("none");
        if let (false, Some(object)) = (is_none, choice.as_object_mut()) {
            object.insert("disable_parallel_tool_use".to_owned(), Value::Bool(true));
        }
    }
    mapped
}

/// `response_format: json_schema` maps onto structured outputs. Plain
/// `json_object` has no counterpart and is left to the prompt.
fn convert_response_format(format: Option<&Value>) -> Option<Value> {
    let format = format?;
    if format.get("type")?.as_str()? != "json_schema" {
        return None;
    }
    let schema = format.get("json_schema")?.get("schema")?;
    Some(json!({"format": {"type": "json_schema", "schema": schema}}))
}

fn build_request<'a>(
    target: &ProviderTarget<'a>,
    request: &ChatRequest,
    stream: bool,
) -> Result<MessagesRequest<'a>, AdapterError> {
    let mut system: Vec<String> = Vec::new();
    let mut turns: Vec<WireMessage> = Vec::with_capacity(request.messages.len());

    for message in &request.messages {
        match message.role {
            Role::System | Role::Developer => {
                let text = message.text();
                if !text.trim().is_empty() {
                    system.push(text.into_owned());
                }
            }
            Role::User => push_turn(&mut turns, "user", content_blocks(message)?),
            Role::Assistant => push_turn(&mut turns, "assistant", assistant_blocks(message)),
            Role::Tool | Role::Function => push_turn(&mut turns, "user", tool_result_blocks(message)),
        }
    }
    if turns.is_empty() {
        return Err(unsupported("the conversation has no user or assistant message"));
    }

    let tools = request.tools.as_deref().map(convert_tools).unwrap_or_default();
    let tool_choice = if tools.is_empty() {
        None
    } else {
        convert_tool_choice(request.tool_choice.as_ref(), request.parallel_tool_calls)
    };

    Ok(MessagesRequest {
        model: target.model,
        max_tokens: request.output_token_limit().unwrap_or(if stream {
            DEFAULT_MAX_TOKENS_STREAMING
        } else {
            DEFAULT_MAX_TOKENS
        }),
        system: (!system.is_empty()).then(|| system.join("\n\n")),
        messages: turns,
        stop_sequences: request
            .stop
            .as_ref()
            .map(|stop| stop.to_vec())
            .unwrap_or_default()
            .into_iter()
            .filter(|sequence| !sequence.trim().is_empty())
            .collect(),
        stream,
        tools,
        tool_choice,
        output_config: convert_response_format(request.response_format.as_ref()),
        metadata: request.user.as_ref().map(|user| json!({"user_id": user})),
    })
}

fn auth(target: &ProviderTarget<'_>) -> Result<(HeaderName, http::HeaderValue), AdapterError> {
    Ok((X_API_KEY, secret_header(target.api_key)?))
}

// ---------------------------------------------------------------------------
// Response translation
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Block {
    Text {
        #[serde(default)]
        text: String,
    },
    ToolUse {
        #[serde(default)]
        id: String,
        #[serde(default)]
        name: String,
        #[serde(default)]
        input: Value,
    },
    Thinking {
        #[serde(default)]
        thinking: String,
    },
    /// Server-tool results, redacted thinking, and block types added later.
    #[serde(other)]
    Other,
}

#[derive(Clone, Copy, Default, Deserialize)]
struct WireUsage {
    #[serde(default)]
    input_tokens: Option<u64>,
    #[serde(default)]
    output_tokens: Option<u64>,
    #[serde(default)]
    cache_creation_input_tokens: Option<u64>,
    #[serde(default)]
    cache_read_input_tokens: Option<u64>,
}

/// Running token totals. Streaming reports them in two instalments (input at
/// the start, output at the end), each cumulative.
#[derive(Clone, Copy, Default)]
struct TokenCounts {
    input: u64,
    output: u64,
    cache_creation: u64,
    cache_read: u64,
}

impl TokenCounts {
    fn absorb(&mut self, usage: WireUsage) {
        if let Some(n) = usage.input_tokens {
            self.input = n;
        }
        if let Some(n) = usage.output_tokens {
            self.output = n;
        }
        if let Some(n) = usage.cache_creation_input_tokens {
            self.cache_creation = n;
        }
        if let Some(n) = usage.cache_read_input_tokens {
            self.cache_read = n;
        }
    }

    /// Anthropic counts cached tokens separately from `input_tokens`; OpenAI
    /// includes them in `prompt_tokens` and itemises them underneath.
    fn to_usage(self) -> Usage {
        let prompt = self.input.saturating_add(self.cache_creation).saturating_add(self.cache_read);
        let mut usage = Usage::new(prompt, self.output);
        if self.cache_read > 0 {
            usage.extra.insert("prompt_tokens_details".to_owned(), json!({"cached_tokens": self.cache_read}));
        }
        usage
    }
}

fn finish_reason(stop_reason: Option<&str>) -> &'static str {
    match stop_reason {
        Some("max_tokens" | "model_context_window_exceeded") => "length",
        Some("tool_use") => "tool_calls",
        Some("refusal") => "content_filter",
        // end_turn, stop_sequence, pause_turn
        _ => "stop",
    }
}

fn tool_call(index: Option<u32>, id: String, name: String, arguments: String) -> ToolCall {
    ToolCall {
        index,
        id: Some(id),
        kind: Some("function".to_owned()),
        function: Some(FunctionCall { name: Some(name), arguments: Some(arguments) }),
        extra: Extra::new(),
    }
}

#[derive(Deserialize)]
struct MessagesResponse {
    #[serde(rename = "type", default)]
    kind: String,
    #[serde(default)]
    id: String,
    #[serde(default)]
    model: String,
    #[serde(default)]
    content: Vec<Block>,
    #[serde(default)]
    stop_reason: Option<String>,
    #[serde(default)]
    usage: Option<WireUsage>,
    #[serde(default)]
    error: Option<Value>,
}

impl ProviderAdapter for AnthropicAdapter {
    fn chat_request(
        &self,
        target: &ProviderTarget<'_>,
        request: &ChatRequest,
        stream: bool,
    ) -> Result<UpstreamRequest, AdapterError> {
        let body = build_request(target, request, stream)?;
        let mut headers = json_headers(stream);
        headers.insert(ANTHROPIC_VERSION, http::HeaderValue::from_static(API_VERSION));
        post_json(format!("{}/messages", target.base_url), headers, auth(target)?, &body)
    }

    fn parse_chat_response(&self, target: &ProviderTarget<'_>, body: &[u8]) -> Result<ChatResponse, AdapterError> {
        let response: MessagesResponse =
            serde_json::from_slice(body).map_err(|e| AdapterError::Decode(e.to_string()))?;
        if let Some(error) = response.error.as_ref().filter(|e| !e.is_null()) {
            return Err(AdapterError::Upstream(UpstreamError::from_value(error)));
        }
        if response.kind != "message" {
            return Err(AdapterError::Decode(format!("expected a `message`, got `{}`", response.kind)));
        }

        let mut text = String::new();
        let mut reasoning = String::new();
        let mut tool_calls = Vec::new();
        for block in response.content {
            match block {
                Block::Text { text: part } => text.push_str(&part),
                Block::Thinking { thinking } => reasoning.push_str(&thinking),
                Block::ToolUse { id, name, input } => {
                    tool_calls.push(tool_call(None, id, name, input.to_string()));
                }
                Block::Other => {}
            }
        }

        let mut extra = Extra::new();
        if !reasoning.is_empty() {
            extra.insert(REASONING_KEY.to_owned(), Value::String(reasoning));
        }
        let has_tools = !tool_calls.is_empty();
        let mut counts = TokenCounts::default();
        counts.absorb(response.usage.unwrap_or_default());

        Ok(ChatResponse {
            id: response.id,
            object: "chat.completion".to_owned(),
            created: now_unix(),
            model: if response.model.is_empty() { target.model.to_owned() } else { response.model },
            choices: vec![Choice {
                index: 0,
                message: ResponseMessage {
                    role: "assistant".to_owned(),
                    content: (!text.is_empty() || !has_tools).then_some(MessageContent::Text(text)),
                    tool_calls: has_tools.then_some(tool_calls),
                    extra,
                },
                finish_reason: Some(finish_reason(response.stop_reason.as_deref()).to_owned()),
                extra: Extra::new(),
            }],
            usage: Some(counts.to_usage()),
            extra: Extra::new(),
        })
    }

    fn stream_translator(&self, target: &ProviderTarget<'_>) -> Box<dyn StreamTranslator> {
        Box::new(AnthropicStream {
            id: String::new(),
            model: target.model.to_owned(),
            created: now_unix(),
            counts: TokenCounts::default(),
            tool_blocks: Vec::new(),
            stop_reason: None,
            done: false,
        })
    }

    fn models_request(&self, target: &ProviderTarget<'_>) -> Result<UpstreamRequest, AdapterError> {
        let mut request = get(format!("{}/models?limit=1000", target.base_url), auth(target)?);
        request.headers.insert(ANTHROPIC_VERSION, http::HeaderValue::from_static(API_VERSION));
        Ok(request)
    }

    fn parse_models(&self, body: &[u8]) -> Result<Vec<String>, AdapterError> {
        #[derive(Deserialize)]
        struct List {
            #[serde(default)]
            data: Vec<Entry>,
        }
        #[derive(Deserialize)]
        struct Entry {
            id: String,
        }
        let list: List = serde_json::from_slice(body).map_err(|e| AdapterError::Decode(e.to_string()))?;
        let mut models: Vec<String> = list.data.into_iter().map(|entry| entry.id).collect();
        models.sort_unstable();
        Ok(models)
    }
}

// ---------------------------------------------------------------------------
// Streaming
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Event {
    MessageStart {
        message: StartedMessage,
    },
    ContentBlockStart {
        index: u64,
        content_block: Block,
    },
    ContentBlockDelta {
        index: u64,
        delta: BlockDelta,
    },
    MessageDelta {
        #[serde(default)]
        delta: MessageDelta,
        #[serde(default)]
        usage: Option<WireUsage>,
    },
    MessageStop {},
    Error {
        #[serde(default)]
        error: Value,
    },
    /// `ping`, `content_block_stop`, and event types added later.
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
struct StartedMessage {
    #[serde(default)]
    id: String,
    #[serde(default)]
    model: String,
    #[serde(default)]
    usage: Option<WireUsage>,
}

#[derive(Default, Deserialize)]
struct MessageDelta {
    #[serde(default)]
    stop_reason: Option<String>,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum BlockDelta {
    TextDelta {
        #[serde(default)]
        text: String,
    },
    InputJsonDelta {
        #[serde(default)]
        partial_json: String,
    },
    ThinkingDelta {
        #[serde(default)]
        thinking: String,
    },
    #[serde(other)]
    Other,
}

struct AnthropicStream {
    id: String,
    model: String,
    created: i64,
    counts: TokenCounts,
    /// Content-block index of each tool call, in order of appearance. The
    /// position in this list is the OpenAI `tool_calls[].index`.
    tool_blocks: Vec<u64>,
    stop_reason: Option<String>,
    done: bool,
}

impl AnthropicStream {
    fn chunk(&self, delta: Delta, finish_reason: Option<String>) -> StreamEvent {
        StreamEvent::Chunk(ChatChunk::single(&self.id, &self.model, self.created, delta, finish_reason))
    }

    fn tool_index(&self, block_index: u64) -> Option<u32> {
        self.tool_blocks.iter().position(|&b| b == block_index).and_then(|p| u32::try_from(p).ok())
    }
}

impl StreamTranslator for AnthropicStream {
    fn on_event(&mut self, event: &SseEvent, out: &mut Vec<StreamEvent>) {
        if self.done || event.data.trim().is_empty() {
            return;
        }
        let parsed: Event = match serde_json::from_str(&event.data) {
            Ok(parsed) => parsed,
            Err(error) => {
                tracing::debug!(%error, "ignoring unparseable Anthropic stream event");
                return;
            }
        };

        match parsed {
            Event::MessageStart { message } => {
                self.id = message.id;
                if !message.model.is_empty() {
                    self.model = message.model;
                }
                self.counts.absorb(message.usage.unwrap_or_default());
                out.push(self.chunk(Delta::role("assistant"), None));
            }
            Event::ContentBlockStart { index, content_block } => match content_block {
                Block::ToolUse { id, name, .. } => {
                    self.tool_blocks.push(index);
                    let call = tool_call(self.tool_index(index), id, name, String::new());
                    out.push(self.chunk(Delta::tool_call(call), None));
                }
                // Text and thinking normally arrive as deltas, but a block may
                // open with content already in it.
                Block::Text { text } if !text.is_empty() => out.push(self.chunk(Delta::text(text), None)),
                Block::Thinking { thinking } if !thinking.is_empty() => {
                    out.push(self.chunk(Delta::reasoning(thinking), None));
                }
                _ => {}
            },
            Event::ContentBlockDelta { index, delta } => match delta {
                BlockDelta::TextDelta { text } if !text.is_empty() => {
                    out.push(self.chunk(Delta::text(text), None));
                }
                BlockDelta::ThinkingDelta { thinking } if !thinking.is_empty() => {
                    out.push(self.chunk(Delta::reasoning(thinking), None));
                }
                BlockDelta::InputJsonDelta { partial_json } if !partial_json.is_empty() => {
                    if let Some(tool_index) = self.tool_index(index) {
                        let call = ToolCall {
                            index: Some(tool_index),
                            function: Some(FunctionCall { name: None, arguments: Some(partial_json) }),
                            ..ToolCall::default()
                        };
                        out.push(self.chunk(Delta::tool_call(call), None));
                    }
                }
                _ => {}
            },
            Event::MessageDelta { delta, usage } => {
                if delta.stop_reason.is_some() {
                    self.stop_reason = delta.stop_reason;
                }
                self.counts.absorb(usage.unwrap_or_default());
            }
            Event::MessageStop {} => {
                self.done = true;
                let reason = finish_reason(self.stop_reason.as_deref()).to_owned();
                out.push(self.chunk(Delta::default(), Some(reason)));
                out.push(StreamEvent::Usage(self.counts.to_usage()));
                out.push(StreamEvent::Done);
            }
            Event::Error { error } => {
                self.done = true;
                out.push(StreamEvent::Error(UpstreamError::from_value(&error)));
            }
            Event::Other => {}
        }
    }

    fn on_end(&mut self, _out: &mut Vec<StreamEvent>) {
        // Completion is signalled by `message_stop`. A connection that closes
        // without one was cut off, and saying otherwise would be a lie.
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{DeltaContent, ProviderKind};

    fn target() -> ProviderTarget<'static> {
        ProviderTarget {
            kind: ProviderKind::Anthropic,
            base_url: "https://api.anthropic.com/v1",
            api_key: "sk-ant-test",
            model: "claude-opus-5-5",
        }
    }

    fn request(value: Value) -> ChatRequest {
        serde_json::from_value(value).unwrap()
    }

    fn translate(value: Value, stream: bool) -> Value {
        let upstream = AnthropicAdapter.chat_request(&target(), &request(value), stream).unwrap();
        serde_json::from_slice(upstream.body.as_ref().unwrap()).unwrap()
    }

    fn stream(payloads: &[Value]) -> Vec<StreamEvent> {
        let mut translator = AnthropicAdapter.stream_translator(&target());
        let mut out = Vec::new();
        for payload in payloads {
            translator.on_event(&SseEvent { event: None, data: payload.to_string() }, &mut out);
        }
        translator.on_end(&mut out);
        out
    }

    fn chunks(events: &[StreamEvent]) -> Vec<&ChatChunk> {
        events.iter().filter_map(|e| if let StreamEvent::Chunk(c) = e { Some(c) } else { None }).collect()
    }

    #[test]
    fn builds_the_documented_request_shape() {
        let upstream = AnthropicAdapter
            .chat_request(
                &target(),
                &request(json!({"model": "ignored", "messages": [{"role": "user", "content": "hi"}]})),
                false,
            )
            .unwrap();

        assert_eq!(upstream.url, "https://api.anthropic.com/v1/messages");
        assert_eq!(upstream.headers["x-api-key"], "sk-ant-test");
        assert!(upstream.headers["x-api-key"].is_sensitive());
        assert_eq!(upstream.headers["anthropic-version"], API_VERSION);
        assert!(upstream.headers.get("authorization").is_none());

        let body: Value = serde_json::from_slice(upstream.body.as_ref().unwrap()).unwrap();
        assert_eq!(
            body,
            json!({
                "model": "claude-opus-5-5",
                "max_tokens": 16000,
                "messages": [{"role": "user", "content": [{"type": "text", "text": "hi"}]}]
            })
        );
    }

    #[test]
    fn system_messages_are_hoisted_and_joined_in_order() {
        let body = translate(
            json!({"messages": [
                {"role": "system", "content": "Channel rules."},
                {"role": "developer", "content": "Be terse."},
                {"role": "user", "content": "hi"}
            ]}),
            false,
        );
        assert_eq!(body["system"], "Channel rules.\n\nBe terse.");
        assert_eq!(body["messages"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn sampling_parameters_are_never_forwarded() {
        let body = translate(
            json!({"messages": [{"role": "user", "content": "hi"}],
                   "temperature": 0.2, "top_p": 0.9, "seed": 1, "frequency_penalty": 0.5,
                   "reasoning_effort": "low", "logit_bias": {}}),
            false,
        );
        let mut keys: Vec<&str> = body.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(keys, ["max_tokens", "messages", "model"]);
    }

    #[test]
    fn output_limits_follow_the_client_then_the_defaults() {
        let msgs = json!([{"role": "user", "content": "hi"}]);
        assert_eq!(translate(json!({"messages": msgs, "max_tokens": 300}), false)["max_tokens"], 300);
        assert_eq!(
            translate(json!({"messages": msgs, "max_tokens": 300, "max_completion_tokens": 900}), false)["max_tokens"],
            900
        );
        assert_eq!(translate(json!({"messages": msgs}), false)["max_tokens"], DEFAULT_MAX_TOKENS);
        let streaming = translate(json!({"messages": msgs}), true);
        assert_eq!(streaming["max_tokens"], DEFAULT_MAX_TOKENS_STREAMING);
        assert_eq!(streaming["stream"], true);
    }

    #[test]
    fn stop_sequences_drop_blank_entries() {
        let msgs = json!([{"role": "user", "content": "hi"}]);
        assert_eq!(translate(json!({"messages": msgs, "stop": "END"}), false)["stop_sequences"], json!(["END"]));
        assert_eq!(
            translate(json!({"messages": msgs, "stop": ["A", " ", "B"]}), false)["stop_sequences"],
            json!(["A", "B"])
        );
        assert!(translate(json!({"messages": msgs, "stop": ["\n"]}), false).get("stop_sequences").is_none());
    }

    #[test]
    fn images_become_base64_or_url_sources() {
        let body = translate(
            json!({"messages": [{"role": "user", "content": [
                {"type": "text", "text": "compare", "cache_control": {"type": "ephemeral"}},
                {"type": "image_url", "image_url": {"url": "data:image/png;base64,iVBOR"}},
                {"type": "image_url", "image_url": "https://example.com/cat.jpg"}
            ]}]}),
            false,
        );
        assert_eq!(
            body["messages"][0]["content"],
            json!([
                {"type": "text", "text": "compare", "cache_control": {"type": "ephemeral"}},
                {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "iVBOR"}},
                {"type": "image", "source": {"type": "url", "url": "https://example.com/cat.jpg"}}
            ])
        );
    }

    #[test]
    fn unsupported_content_is_refused_rather_than_dropped() {
        let result = AnthropicAdapter.chat_request(
            &target(),
            &request(json!({"messages": [{"role": "user", "content": [
                {"type": "input_audio", "input_audio": {"data": "AAAA", "format": "wav"}}
            ]}]})),
            false,
        );
        assert!(matches!(result, Err(AdapterError::Unsupported { .. })));
    }

    #[test]
    fn a_tool_round_trip_is_restructured_into_blocks() {
        let body = translate(
            json!({
                "messages": [
                    {"role": "user", "content": "weather in Oslo and Rome?"},
                    {"role": "assistant", "content": "Checking.", "tool_calls": [
                        {"id": "call_1", "type": "function", "function": {"name": "get_weather", "arguments": "{\"city\":\"Oslo\"}"}},
                        {"id": "call_2", "type": "function", "function": {"name": "get_weather", "arguments": ""}}
                    ]},
                    {"role": "tool", "tool_call_id": "call_1", "content": "4C"},
                    {"role": "tool", "tool_call_id": "call_2", "content": "19C"},
                    {"role": "user", "content": "thanks"}
                ],
                "tools": [{"type": "function", "function": {
                    "name": "get_weather", "description": "Look up weather",
                    "parameters": {"type": "object", "properties": {"city": {"type": "string"}}}
                }}],
                "tool_choice": "auto"
            }),
            false,
        );

        assert_eq!(
            body["messages"],
            json!([
                {"role": "user", "content": [{"type": "text", "text": "weather in Oslo and Rome?"}]},
                {"role": "assistant", "content": [
                    {"type": "text", "text": "Checking."},
                    {"type": "tool_use", "id": "call_1", "name": "get_weather", "input": {"city": "Oslo"}},
                    {"type": "tool_use", "id": "call_2", "name": "get_weather", "input": {}}
                ]},
                // Both results and the follow-up share one user turn, results first.
                {"role": "user", "content": [
                    {"type": "tool_result", "tool_use_id": "call_1", "content": "4C"},
                    {"type": "tool_result", "tool_use_id": "call_2", "content": "19C"},
                    {"type": "text", "text": "thanks"}
                ]}
            ])
        );
        assert_eq!(
            body["tools"],
            json!([{"name": "get_weather", "description": "Look up weather",
                    "input_schema": {"type": "object", "properties": {"city": {"type": "string"}}}}])
        );
        assert_eq!(body["tool_choice"], json!({"type": "auto"}));
    }

    #[test]
    fn tool_choice_variants_map_faithfully() {
        let named = json!({"type": "function", "function": {"name": "f"}});
        assert_eq!(convert_tool_choice(Some(&json!("required")), None), Some(json!({"type": "any"})));
        assert_eq!(convert_tool_choice(Some(&json!("none")), None), Some(json!({"type": "none"})));
        assert_eq!(convert_tool_choice(Some(&named), None), Some(json!({"type": "tool", "name": "f"})));
        assert_eq!(convert_tool_choice(None, None), None);
        assert_eq!(
            convert_tool_choice(None, Some(false)),
            Some(json!({"type": "auto", "disable_parallel_tool_use": true}))
        );
        assert_eq!(
            convert_tool_choice(Some(&json!("none")), Some(false)),
            Some(json!({"type": "none"})),
            "`none` takes no parallelism flag"
        );
    }

    #[test]
    fn tool_choice_is_omitted_when_there_are_no_tools() {
        let body = translate(
            json!({"messages": [{"role": "user", "content": "hi"}], "tool_choice": "auto", "parallel_tool_calls": false}),
            false,
        );
        assert!(body.get("tool_choice").is_none());
        assert!(body.get("tools").is_none());
    }

    #[test]
    fn json_schema_response_format_maps_to_structured_outputs() {
        let schema = json!({"type": "object", "properties": {"n": {"type": "integer"}}, "required": ["n"], "additionalProperties": false});
        let body = translate(
            json!({"messages": [{"role": "user", "content": "hi"}],
                   "response_format": {"type": "json_schema", "json_schema": {"name": "out", "strict": true, "schema": schema}}}),
            false,
        );
        assert_eq!(body["output_config"], json!({"format": {"type": "json_schema", "schema": schema}}));

        let plain = translate(
            json!({"messages": [{"role": "user", "content": "hi"}], "response_format": {"type": "json_object"}}),
            false,
        );
        assert!(plain.get("output_config").is_none());
    }

    #[test]
    fn a_conversation_with_only_a_system_prompt_is_refused() {
        let result = AnthropicAdapter.chat_request(
            &target(),
            &request(json!({"messages": [{"role": "system", "content": "rules"}]})),
            false,
        );
        assert!(matches!(result, Err(AdapterError::Unsupported { .. })));
    }

    #[test]
    fn a_text_response_becomes_a_completion() {
        let body = json!({
            "id": "msg_01", "type": "message", "role": "assistant", "model": "claude-opus-5-5",
            "content": [{"type": "thinking", "thinking": "", "signature": "sig"}, {"type": "text", "text": "Hello"}, {"type": "text", "text": " there"}],
            "stop_reason": "end_turn",
            "usage": {"input_tokens": 10, "output_tokens": 4, "cache_read_input_tokens": 90, "cache_creation_input_tokens": 5}
        });
        let response = AnthropicAdapter.parse_chat_response(&target(), body.to_string().as_bytes()).unwrap();

        assert_eq!(response.id, "msg_01");
        assert_eq!(response.model, "claude-opus-5-5");
        assert_eq!(response.first_text(), "Hello there");
        assert_eq!(response.first_finish_reason(), Some("stop"));
        assert!(response.choices[0].message.extra.is_empty(), "empty thinking is not surfaced");

        let usage = response.usage.unwrap();
        assert_eq!(usage.prompt_tokens, 105, "cached tokens count towards the prompt");
        assert_eq!(usage.completion_tokens, 4);
        assert_eq!(usage.total_tokens, 109);
        assert_eq!(usage.extra["prompt_tokens_details"], json!({"cached_tokens": 90}));
    }

    #[test]
    fn a_tool_use_response_becomes_tool_calls() {
        let body = json!({
            "id": "msg_02", "type": "message", "model": "claude-opus-5-5",
            "content": [
                {"type": "tool_use", "id": "toolu_1", "name": "get_weather", "input": {"city": "Oslo"}},
                {"type": "server_tool_use", "id": "srv", "name": "web_search", "input": {}}
            ],
            "stop_reason": "tool_use",
            "usage": {"input_tokens": 1, "output_tokens": 2}
        });
        let response = AnthropicAdapter.parse_chat_response(&target(), body.to_string().as_bytes()).unwrap();
        let message = &response.choices[0].message;

        assert_eq!(message.content, None);
        assert_eq!(response.first_finish_reason(), Some("tool_calls"));
        let calls = message.tool_calls.as_ref().unwrap();
        assert_eq!(calls.len(), 1, "unknown block types are ignored");
        assert_eq!(calls[0].id.as_deref(), Some("toolu_1"));
        assert_eq!(calls[0].function.as_ref().unwrap().arguments.as_deref(), Some("{\"city\":\"Oslo\"}"));
    }

    #[test]
    fn stop_reasons_map_onto_finish_reasons() {
        for (stop, finish) in [
            ("end_turn", "stop"),
            ("stop_sequence", "stop"),
            ("pause_turn", "stop"),
            ("max_tokens", "length"),
            ("model_context_window_exceeded", "length"),
            ("tool_use", "tool_calls"),
            ("refusal", "content_filter"),
        ] {
            assert_eq!(finish_reason(Some(stop)), finish, "{stop}");
        }
        assert_eq!(finish_reason(None), "stop");
    }

    #[test]
    fn an_error_payload_is_not_mistaken_for_a_message() {
        let body = br#"{"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#;
        match AnthropicAdapter.parse_chat_response(&target(), body) {
            Err(AdapterError::Upstream(error)) => {
                assert_eq!(error.message, "Overloaded");
                assert_eq!(error.kind.as_deref(), Some("overloaded_error"));
            }
            other => panic!("expected an upstream error, got {other:?}"),
        }
        assert!(matches!(AnthropicAdapter.parse_chat_response(&target(), b"{}"), Err(AdapterError::Decode(_))));
    }

    #[test]
    fn a_text_stream_is_translated_event_by_event() {
        let out = stream(&[
            json!({"type": "message_start", "message": {"id": "msg_9", "model": "claude-opus-5-5", "usage": {"input_tokens": 12, "output_tokens": 1}}}),
            json!({"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}}),
            json!({"type": "ping"}),
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "Hel"}}),
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "lo"}}),
            json!({"type": "content_block_stop", "index": 0}),
            json!({"type": "message_delta", "delta": {"stop_reason": "end_turn"}, "usage": {"output_tokens": 7}}),
            json!({"type": "message_stop"}),
        ]);

        let chunks_seen = chunks(&out);
        assert_eq!(chunks_seen.len(), 4, "role, two text deltas, finish");
        assert!(chunks_seen.iter().all(|c| c.id == "msg_9" && c.model == "claude-opus-5-5"));
        assert_eq!(chunks_seen[0].choices[0].delta.role.as_deref(), Some("assistant"));
        assert!(!chunks_seen[0].choices[0].delta.has_output());
        assert_eq!(chunks_seen[1].choices[0].delta.content, Some(DeltaContent::Text("Hel".into())));
        assert_eq!(chunks_seen[2].choices[0].delta.content, Some(DeltaContent::Text("lo".into())));
        assert_eq!(chunks_seen[3].choices[0].finish_reason.as_deref(), Some("stop"));

        assert!(
            matches!(&out[out.len() - 2], StreamEvent::Usage(u) if u.prompt_tokens == 12 && u.completion_tokens == 7)
        );
        assert_eq!(out.last(), Some(&StreamEvent::Done));
    }

    #[test]
    fn streamed_tool_calls_get_dense_indexes() {
        let out = stream(&[
            json!({"type": "message_start", "message": {"id": "m", "model": "x"}}),
            json!({"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}}),
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "Looking."}}),
            json!({"type": "content_block_start", "index": 1, "content_block": {"type": "tool_use", "id": "toolu_a", "name": "f", "input": {}}}),
            json!({"type": "content_block_delta", "index": 1, "delta": {"type": "input_json_delta", "partial_json": "{\"a\":"}}),
            json!({"type": "content_block_delta", "index": 1, "delta": {"type": "input_json_delta", "partial_json": "1}"}}),
            json!({"type": "content_block_start", "index": 2, "content_block": {"type": "tool_use", "id": "toolu_b", "name": "g", "input": {}}}),
            json!({"type": "content_block_delta", "index": 2, "delta": {"type": "input_json_delta", "partial_json": "{}"}}),
            json!({"type": "message_delta", "delta": {"stop_reason": "tool_use"}, "usage": {"output_tokens": 20}}),
            json!({"type": "message_stop"}),
        ]);

        // Replaying the chunks through the aggregate is the real contract:
        // an OpenAI client must be able to reassemble both calls.
        let mut aggregate = crate::model::StreamAggregate::new(4096);
        for chunk in chunks(&out) {
            aggregate.observe(chunk);
        }
        let response = aggregate.into_response();
        let message = &response.choices[0].message;
        assert_eq!(response.first_text(), "Looking.");
        assert_eq!(response.first_finish_reason(), Some("tool_calls"));
        let calls = message.tool_calls.as_ref().unwrap();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].id.as_deref(), Some("toolu_a"));
        assert_eq!(calls[0].function.as_ref().unwrap().name.as_deref(), Some("f"));
        assert_eq!(calls[0].function.as_ref().unwrap().arguments.as_deref(), Some("{\"a\":1}"));
        assert_eq!(calls[1].id.as_deref(), Some("toolu_b"));
        assert_eq!(calls[1].function.as_ref().unwrap().arguments.as_deref(), Some("{}"));
    }

    #[test]
    fn thinking_is_streamed_as_reasoning_content() {
        let out = stream(&[
            json!({"type": "message_start", "message": {"id": "m", "model": "x"}}),
            json!({"type": "content_block_start", "index": 0, "content_block": {"type": "thinking", "thinking": ""}}),
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "thinking_delta", "thinking": "Considering"}}),
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "signature_delta", "signature": "abc"}}),
            json!({"type": "message_stop"}),
        ]);
        let chunks_seen = chunks(&out);
        assert_eq!(chunks_seen.len(), 3, "role, reasoning, finish; the signature is dropped");
        assert_eq!(chunks_seen[1].choices[0].delta.reasoning_text(), Some("Considering"));
    }

    #[test]
    fn an_in_band_error_is_reported_and_ends_translation() {
        let out = stream(&[
            json!({"type": "message_start", "message": {"id": "m", "model": "x"}}),
            json!({"type": "error", "error": {"type": "overloaded_error", "message": "Overloaded"}}),
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "late"}}),
        ]);
        assert_eq!(out.len(), 2);
        assert!(matches!(&out[1], StreamEvent::Error(e) if e.kind.as_deref() == Some("overloaded_error")));
    }

    #[test]
    fn a_stream_cut_before_message_stop_is_not_reported_as_done() {
        let out = stream(&[
            json!({"type": "message_start", "message": {"id": "m", "model": "x"}}),
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "par"}}),
        ]);
        assert!(!out.contains(&StreamEvent::Done));
        assert!(!out.iter().any(|e| matches!(e, StreamEvent::Usage(_))));
    }

    #[test]
    fn models_are_listed_with_the_version_header() {
        let request = AnthropicAdapter.models_request(&target()).unwrap();
        assert_eq!(request.url, "https://api.anthropic.com/v1/models?limit=1000");
        assert_eq!(request.headers["anthropic-version"], API_VERSION);
        assert_eq!(
            AnthropicAdapter
                .parse_models(br#"{"data":[{"id":"claude-sonnet-5-5"},{"id":"claude-haiku-5-5"}],"has_more":false}"#)
                .unwrap(),
            ["claude-haiku-5-5", "claude-sonnet-5-5"]
        );
    }
}
