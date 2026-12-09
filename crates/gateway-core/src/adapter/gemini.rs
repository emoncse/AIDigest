//! Google Gemini (`models/{model}:generateContent` and `:streamGenerateContent`).
//!
//! Differences from the canonical format that this adapter bridges:
//!
//! * The model is part of the URL, not the body, so it is validated before it
//!   is interpolated into a path.
//! * The system prompt is a top-level `systemInstruction`; the assistant role
//!   is called `model`; tool results are `functionResponse` parts in a `user`
//!   turn.
//! * Tool calls carry a `thoughtSignature` that Gemini 3 and later require
//!   back on the next request. It travels through the canonical format in
//!   `tool_calls[].extra_content.google.thought_signature`, the same place
//!   Google's own OpenAI-compatible endpoint puts it.
//! * A stream has no terminator event: it ends when the connection does, so
//!   completion is recognised by the `finishReason` on the last chunk.

use std::collections::HashMap;

use http::HeaderName;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::{
    AdapterError, ProviderAdapter, ProviderTarget, StreamEvent, StreamTranslator, UpstreamError, UpstreamRequest,
    arguments_object, get, json_headers, now_unix, parse_data_url, post_json, secret_header,
};
use crate::model::{
    ChatChunk, ChatMessage, ChatRequest, ChatResponse, Choice, ContentPart, Delta, Extra, FunctionCall, ImageRef,
    MessageContent, REASONING_KEY, ResponseMessage, Role, StopSequences, ToolCall, ToolDefinition, Usage,
};
use crate::sse::SseEvent;

const X_GOOG_API_KEY: HeaderName = HeaderName::from_static("x-goog-api-key");
const PROVIDER: &str = "Gemini";

/// Documented placeholder that tells the API to skip signature validation for
/// a function call it did not produce itself, e.g. one made by another
/// provider earlier in a conversation that has since failed over to Gemini.
const BYPASS_SIGNATURE: &str = "skip_thought_signature_validator";

/// The API rejects more than five stop sequences.
const MAX_STOP_SEQUENCES: usize = 5;
const MAX_MODEL_ID_LEN: usize = 128;

#[derive(Debug)]
pub struct GeminiAdapter;

fn unsupported(reason: impl Into<String>) -> AdapterError {
    AdapterError::Unsupported { provider: PROVIDER, reason: reason.into() }
}

fn auth(target: &ProviderTarget<'_>) -> Result<(HeaderName, http::HeaderValue), AdapterError> {
    Ok((X_GOOG_API_KEY, secret_header(target.api_key)?))
}

/// Validates a model id before it becomes part of a URL path. Without this a
/// model such as `x:generateContent?key=...` or `../files` would let a client
/// steer the request to a different endpoint.
fn model_id(model: &str) -> Result<&str, AdapterError> {
    let id = model.strip_prefix("models/").unwrap_or(model);
    let valid = !id.is_empty()
        && id.len() <= MAX_MODEL_ID_LEN
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    if valid { Ok(id) } else { Err(unsupported(format!("`{model}` is not a valid Gemini model id"))) }
}

/// Gemini 3 and later answer HTTP 400 when the first function call of a step
/// comes back without a thought signature; earlier generations do not check.
/// Unversioned aliases (`gemini-flash-latest`) track the newest generation.
fn requires_thought_signature(model: &str) -> bool {
    let Some(rest) = model.strip_prefix("gemini-") else { return false };
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    digits.parse::<u32>().map_or(true, |major| major >= 3)
}

fn new_call_id() -> String {
    format!("call_{}", Uuid::now_v7().simple())
}

// ---------------------------------------------------------------------------
// Request translation
// ---------------------------------------------------------------------------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GenerateRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    system_instruction: Option<WireContent>,
    contents: Vec<WireContent>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tools: Vec<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_config: Option<Value>,
    #[serde(skip_serializing_if = "Map::is_empty")]
    generation_config: Map<String, Value>,
}

#[derive(Serialize)]
struct WireContent {
    #[serde(skip_serializing_if = "Option::is_none")]
    role: Option<&'static str>,
    parts: Vec<Value>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TurnKind {
    User,
    Model,
    /// Function responses are sent in the `user` role, but as a turn of their
    /// own: the API pairs it part-for-part with the preceding function calls.
    FunctionResults,
}

impl TurnKind {
    fn wire_role(self) -> &'static str {
        match self {
            Self::User | Self::FunctionResults => "user",
            Self::Model => "model",
        }
    }
}

struct Turn {
    kind: TurnKind,
    parts: Vec<Value>,
}

/// Appends parts, merging into the previous turn when it is of the same kind.
/// This is what gathers the results of parallel tool calls into the single
/// turn that has to answer them.
fn push_turn(turns: &mut Vec<Turn>, kind: TurnKind, parts: Vec<Value>) {
    if parts.is_empty() {
        return;
    }
    match turns.last_mut() {
        Some(last) if last.kind == kind => last.parts.extend(parts),
        _ => turns.push(Turn { kind, parts }),
    }
}

fn text_part(text: &str) -> Option<Value> {
    (!text.trim().is_empty()).then(|| json!({"text": text}))
}

fn inline_data(mime_type: &str, data: &str) -> Value {
    json!({"inlineData": {"mimeType": mime_type, "data": data}})
}

fn guess_mime_type(url: &str) -> Option<&'static str> {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let (_, extension) = path.rsplit_once('.')?;
    Some(match extension.to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "heic" => "image/heic",
        "heif" => "image/heif",
        "pdf" => "application/pdf",
        _ => return None,
    })
}

fn image_part(url: &str) -> Result<Value, AdapterError> {
    if let Some((mime_type, data)) = parse_data_url(url) {
        return Ok(inline_data(mime_type, data));
    }
    if url.starts_with("https://") || url.starts_with("http://") {
        let mut file = Map::new();
        if let Some(mime_type) = guess_mime_type(url) {
            file.insert("mimeType".to_owned(), json!(mime_type));
        }
        file.insert("fileUri".to_owned(), json!(url));
        return Ok(json!({"fileData": file}));
    }
    Err(unsupported("image_url must be an http(s) URL or a base64 data URL"))
}

fn audio_part(part: &ContentPart) -> Result<Value, AdapterError> {
    let audio = part.extra.get("input_audio");
    let field = |key: &str| audio.and_then(|a| a.get(key)).and_then(Value::as_str).filter(|v| !v.is_empty());
    match (field("data"), field("format").filter(|f| f.bytes().all(|b| b.is_ascii_alphanumeric()))) {
        (Some(data), Some(format)) => Ok(inline_data(&format!("audio/{}", format.to_ascii_lowercase()), data)),
        _ => Err(unsupported("input_audio needs base64 `data` and a `format`")),
    }
}

fn file_part(part: &ContentPart) -> Result<Value, AdapterError> {
    let data_url = part.extra.get("file").and_then(|file| file.get("file_data")).and_then(Value::as_str);
    match data_url.and_then(parse_data_url) {
        Some((mime_type, data)) => Ok(inline_data(mime_type, data)),
        None => Err(unsupported("file parts must carry `file_data` as a base64 data URL")),
    }
}

fn user_parts(message: &ChatMessage) -> Result<Vec<Value>, AdapterError> {
    match &message.content {
        None => Ok(Vec::new()),
        Some(MessageContent::Text(text)) => Ok(text_part(text).into_iter().collect()),
        Some(MessageContent::Parts(parts)) => {
            let mut out = Vec::with_capacity(parts.len());
            for part in parts {
                match part.kind.as_str() {
                    "text" => out.extend(text_part(part.text.as_deref().unwrap_or_default())),
                    "image_url" => {
                        let url = part
                            .image_url
                            .as_ref()
                            .map(ImageRef::url)
                            .ok_or_else(|| unsupported("image_url part is missing its url"))?;
                        out.push(image_part(url)?);
                    }
                    "input_audio" => out.push(audio_part(part)?),
                    "file" => out.push(file_part(part)?),
                    other => {
                        return Err(unsupported(format!("content part type `{other}` has no equivalent")));
                    }
                }
            }
            Ok(out)
        }
    }
}

fn thought_signature(call: &ToolCall) -> Option<&str> {
    call.extra
        .get("extra_content")?
        .get("google")?
        .get("thought_signature")?
        .as_str()
        .filter(|signature| !signature.is_empty())
}

fn function_name(call: &ToolCall) -> Option<&str> {
    call.function.as_ref()?.name.as_deref().filter(|name| !name.is_empty())
}

/// Parts of one assistant message: its text, then its function calls.
///
/// Only the first function call of a step needs a signature. When the client
/// returned none at all — the call was made by a different provider, or the
/// client dropped the field — the documented bypass value keeps a Gemini 3+
/// model from rejecting the whole conversation.
fn model_parts(message: &ChatMessage, needs_signature: bool) -> Vec<Value> {
    let mut parts: Vec<Value> = text_part(&message.text()).into_iter().collect();

    let calls: Vec<(&ToolCall, &str)> =
        message.tool_calls.iter().flatten().filter_map(|call| Some((call, function_name(call)?))).collect();
    let any_signed = calls.iter().any(|(call, _)| thought_signature(call).is_some());

    for (position, (call, name)) in calls.iter().enumerate() {
        let mut function_call = Map::new();
        if let Some(id) = call.id.as_deref().filter(|id| !id.is_empty()) {
            function_call.insert("id".to_owned(), json!(id));
        }
        function_call.insert("name".to_owned(), json!(name));
        function_call
            .insert("args".to_owned(), arguments_object(call.function.as_ref().and_then(|f| f.arguments.as_deref())));

        let mut part = Map::new();
        part.insert("functionCall".to_owned(), Value::Object(function_call));
        let signature = thought_signature(call)
            .or_else(|| (needs_signature && !any_signed && position == 0).then_some(BYPASS_SIGNATURE));
        if let Some(signature) = signature {
            part.insert("thoughtSignature".to_owned(), json!(signature));
        }
        parts.push(Value::Object(part));
    }
    parts
}

/// A tool result as a `functionResponse` part, or `None` when the function it
/// answers cannot be identified (Gemini addresses results by function name,
/// which an OpenAI `tool` message does not carry).
fn function_response(message: &ChatMessage, call_names: &HashMap<&str, &str>) -> Option<Value> {
    let id = message.tool_call_id.as_deref().filter(|id| !id.is_empty());
    let name = id.and_then(|id| call_names.get(id).copied()).or(message.name.as_deref())?;

    let text = message.text();
    // The API requires an object. A tool that already returned one is passed
    // through as-is; anything else is wrapped.
    let response = match serde_json::from_str::<Value>(text.trim()) {
        Ok(object @ Value::Object(_)) => object,
        Ok(other) => json!({"result": other}),
        Err(_) => json!({"result": text}),
    };

    let mut function_response = Map::new();
    if let Some(id) = id {
        function_response.insert("id".to_owned(), json!(id));
    }
    function_response.insert("name".to_owned(), json!(name));
    function_response.insert("response".to_owned(), response);
    Some(json!({"functionResponse": function_response}))
}

fn convert_tools(tools: &[ToolDefinition]) -> Vec<Value> {
    let declarations: Vec<Value> = tools
        .iter()
        .filter(|tool| tool.kind == "function")
        .filter_map(|tool| tool.function.as_ref())
        .map(|function| {
            let mut declaration = Map::new();
            declaration.insert("name".to_owned(), json!(function.name));
            if let Some(description) = &function.description {
                declaration.insert("description".to_owned(), json!(description));
            }
            if let Some(parameters) = &function.parameters {
                declaration.insert("parametersJsonSchema".to_owned(), parameters.clone());
            }
            Value::Object(declaration)
        })
        .collect();

    if declarations.is_empty() { Vec::new() } else { vec![json!({"functionDeclarations": declarations})] }
}

fn convert_tool_choice(choice: Option<&Value>) -> Option<Value> {
    let config = match choice? {
        Value::String(mode) => match mode.as_str() {
            "auto" => json!({"mode": "AUTO"}),
            "none" => json!({"mode": "NONE"}),
            "required" => json!({"mode": "ANY"}),
            _ => return None,
        },
        Value::Object(object) => {
            let name = object.get("function")?.get("name")?.as_str()?;
            json!({"mode": "ANY", "allowedFunctionNames": [name]})
        }
        _ => return None,
    };
    Some(json!({"functionCallingConfig": config}))
}

fn generation_config(request: &ChatRequest) -> Map<String, Value> {
    let mut config = Map::new();
    if let Some(temperature) = request.temperature {
        config.insert("temperature".to_owned(), json!(temperature));
    }
    if let Some(top_p) = request.top_p {
        config.insert("topP".to_owned(), json!(top_p));
    }
    if let Some(limit) = request.output_token_limit() {
        config.insert("maxOutputTokens".to_owned(), json!(limit));
    }

    let stop_sequences: Vec<String> = request
        .stop
        .as_ref()
        .map(StopSequences::to_vec)
        .unwrap_or_default()
        .into_iter()
        .filter(|sequence| !sequence.is_empty())
        .take(MAX_STOP_SEQUENCES)
        .collect();
    if !stop_sequences.is_empty() {
        config.insert("stopSequences".to_owned(), json!(stop_sequences));
    }

    // Gemini's seed is a 32-bit integer; a larger OpenAI seed is dropped
    // rather than truncated into a different one.
    let seed = request.extra.get("seed").and_then(Value::as_i64).and_then(|seed| i32::try_from(seed).ok());
    if let Some(seed) = seed {
        config.insert("seed".to_owned(), json!(seed));
    }

    let format = request.response_format.as_ref();
    match format.and_then(|f| f.get("type")).and_then(Value::as_str) {
        Some("json_object") => {
            config.insert("responseMimeType".to_owned(), json!("application/json"));
        }
        Some("json_schema") => {
            config.insert("responseMimeType".to_owned(), json!("application/json"));
            if let Some(schema) = format.and_then(|f| f.get("json_schema")).and_then(|s| s.get("schema")) {
                config.insert("responseJsonSchema".to_owned(), schema.clone());
            }
        }
        _ => {}
    }
    config
}

fn build_request(model: &str, request: &ChatRequest) -> Result<GenerateRequest, AdapterError> {
    let needs_signature = requires_thought_signature(model);
    let mut system: Vec<String> = Vec::new();
    let mut turns: Vec<Turn> = Vec::with_capacity(request.messages.len());
    // tool_call_id -> function name, learned from the assistant turns.
    let mut call_names: HashMap<&str, &str> = HashMap::new();

    for message in &request.messages {
        match message.role {
            Role::System | Role::Developer => {
                let text = message.text();
                if !text.trim().is_empty() {
                    system.push(text.into_owned());
                }
            }
            Role::User => push_turn(&mut turns, TurnKind::User, user_parts(message)?),
            Role::Assistant => {
                for call in message.tool_calls.iter().flatten() {
                    if let (Some(id), Some(name)) = (call.id.as_deref(), function_name(call)) {
                        call_names.insert(id, name);
                    }
                }
                push_turn(&mut turns, TurnKind::Model, model_parts(message, needs_signature));
            }
            Role::Tool | Role::Function => match function_response(message, &call_names) {
                Some(part) => push_turn(&mut turns, TurnKind::FunctionResults, vec![part]),
                None => {
                    let text = format!("[tool result]\n{}", message.text());
                    push_turn(&mut turns, TurnKind::User, text_part(&text).into_iter().collect());
                }
            },
        }
    }
    if turns.is_empty() {
        return Err(unsupported("the conversation has no user or assistant message"));
    }

    let tools = request.tools.as_deref().map(convert_tools).unwrap_or_default();
    let tool_config = if tools.is_empty() { None } else { convert_tool_choice(request.tool_choice.as_ref()) };

    Ok(GenerateRequest {
        system_instruction: (!system.is_empty())
            .then(|| WireContent { role: None, parts: vec![json!({"text": system.join("\n\n")})] }),
        contents: turns
            .into_iter()
            .map(|turn| WireContent { role: Some(turn.kind.wire_role()), parts: turn.parts })
            .collect(),
        tools,
        tool_config,
        generation_config: generation_config(request),
    })
}

// ---------------------------------------------------------------------------
// Response translation
// ---------------------------------------------------------------------------

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GenerateResponse {
    #[serde(default)]
    candidates: Vec<Candidate>,
    #[serde(default)]
    usage_metadata: Option<UsageMetadata>,
    #[serde(default)]
    model_version: Option<String>,
    #[serde(default)]
    response_id: Option<String>,
    #[serde(default)]
    prompt_feedback: Option<PromptFeedback>,
    #[serde(default)]
    error: Option<Value>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Candidate {
    #[serde(default)]
    content: Option<WireResponseContent>,
    #[serde(default)]
    finish_reason: Option<String>,
    #[serde(default)]
    finish_message: Option<String>,
}

#[derive(Default, Deserialize)]
struct WireResponseContent {
    #[serde(default)]
    parts: Vec<Part>,
}

/// A response part. Kinds the gateway has no canonical form for (inline
/// media, code execution) deserialize with every field empty and are skipped.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Part {
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    thought: Option<bool>,
    #[serde(default)]
    function_call: Option<WireFunctionCall>,
    #[serde(default)]
    thought_signature: Option<String>,
}

#[derive(Deserialize)]
struct WireFunctionCall {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    name: String,
    #[serde(default)]
    args: Option<Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PromptFeedback {
    #[serde(default)]
    block_reason: Option<String>,
}

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UsageMetadata {
    #[serde(default)]
    prompt_token_count: Option<u64>,
    #[serde(default)]
    candidates_token_count: Option<u64>,
    #[serde(default)]
    thoughts_token_count: Option<u64>,
    #[serde(default)]
    cached_content_token_count: Option<u64>,
}

impl UsageMetadata {
    /// `promptTokenCount` already includes cached tokens, as OpenAI's
    /// `prompt_tokens` does. Thinking tokens are reported separately from the
    /// visible output and are folded into `completion_tokens`, again matching
    /// OpenAI, so that the two always add up to what was billed.
    fn to_usage(self) -> Usage {
        let thoughts = self.thoughts_token_count.unwrap_or(0);
        let completion = self.candidates_token_count.unwrap_or(0).saturating_add(thoughts);
        let mut usage = Usage::new(self.prompt_token_count.unwrap_or(0), completion);
        if thoughts > 0 {
            usage.extra.insert("completion_tokens_details".to_owned(), json!({"reasoning_tokens": thoughts}));
        }
        if let Some(cached) = self.cached_content_token_count.filter(|&n| n > 0) {
            usage.extra.insert("prompt_tokens_details".to_owned(), json!({"cached_tokens": cached}));
        }
        usage
    }
}

enum Finish {
    Reason(&'static str),
    /// The generation broke rather than ended; there is no usable answer.
    Failed,
}

fn classify_finish(reason: &str) -> Finish {
    match reason {
        "MAX_TOKENS" => Finish::Reason("length"),
        "SAFETY" | "RECITATION" | "LANGUAGE" | "BLOCKLIST" | "PROHIBITED_CONTENT" | "SPII" | "IMAGE_SAFETY" => {
            Finish::Reason("content_filter")
        }
        "MALFORMED_FUNCTION_CALL" | "UNEXPECTED_TOOL_CALL" | "TOO_MANY_TOOL_CALLS" | "MISSING_THOUGHT_SIGNATURE" => {
            Finish::Failed
        }
        // STOP, OTHER, and values added later.
        _ => Finish::Reason("stop"),
    }
}

fn generation_failure(reason: &str, message: Option<String>) -> UpstreamError {
    UpstreamError {
        message: message
            .filter(|m| !m.trim().is_empty())
            .unwrap_or_else(|| format!("the model stopped without a usable answer ({reason})")),
        kind: Some(reason.to_owned()),
        code: None,
    }
}

fn tool_call(call: WireFunctionCall, signature: Option<String>, index: Option<u32>) -> ToolCall {
    let mut extra = Extra::new();
    if let Some(signature) = signature.filter(|s| !s.is_empty()) {
        extra.insert("extra_content".to_owned(), json!({"google": {"thought_signature": signature}}));
    }
    ToolCall {
        index,
        id: Some(call.id.filter(|id| !id.is_empty()).unwrap_or_else(new_call_id)),
        kind: Some("function".to_owned()),
        function: Some(FunctionCall {
            name: Some(call.name),
            arguments: Some(call.args.map_or_else(|| "{}".to_owned(), |args| args.to_string())),
        }),
        extra,
    }
}

fn blocked_message(reason: &str) -> String {
    format!("The prompt was blocked by Gemini ({reason}).")
}

impl ProviderAdapter for GeminiAdapter {
    fn chat_request(
        &self,
        target: &ProviderTarget<'_>,
        request: &ChatRequest,
        stream: bool,
    ) -> Result<UpstreamRequest, AdapterError> {
        let model = model_id(target.model)?;
        let body = build_request(model, request)?;
        let method = if stream { "streamGenerateContent?alt=sse" } else { "generateContent" };
        post_json(format!("{}/models/{model}:{method}", target.base_url), json_headers(stream), auth(target)?, &body)
    }

    fn parse_chat_response(&self, target: &ProviderTarget<'_>, body: &[u8]) -> Result<ChatResponse, AdapterError> {
        let response: GenerateResponse =
            serde_json::from_slice(body).map_err(|e| AdapterError::Decode(e.to_string()))?;
        if let Some(error) = response.error.as_ref().filter(|e| !e.is_null()) {
            return Err(AdapterError::Upstream(UpstreamError::from_value(error)));
        }

        let mut choices = Vec::with_capacity(response.candidates.len().max(1));
        for (position, candidate) in response.candidates.into_iter().enumerate() {
            let mut text = String::new();
            let mut reasoning = String::new();
            let mut tool_calls = Vec::new();
            for part in candidate.content.unwrap_or_default().parts {
                if let Some(call) = part.function_call {
                    tool_calls.push(tool_call(call, part.thought_signature, None));
                } else if let Some(piece) = part.text {
                    if part.thought == Some(true) { reasoning.push_str(&piece) } else { text.push_str(&piece) }
                }
            }

            let upstream_reason = candidate.finish_reason.as_deref().unwrap_or("STOP");
            let has_tools = !tool_calls.is_empty();
            let finish_reason = match classify_finish(upstream_reason) {
                Finish::Failed => {
                    return Err(AdapterError::Upstream(generation_failure(upstream_reason, candidate.finish_message)));
                }
                Finish::Reason("stop") if has_tools => "tool_calls",
                Finish::Reason(reason) => reason,
            };

            let mut extra = Extra::new();
            if !reasoning.is_empty() {
                extra.insert(REASONING_KEY.to_owned(), Value::String(reasoning));
            }
            choices.push(Choice {
                index: u32::try_from(position).unwrap_or(u32::MAX),
                message: ResponseMessage {
                    role: "assistant".to_owned(),
                    content: (!text.is_empty() || !has_tools).then_some(MessageContent::Text(text)),
                    tool_calls: has_tools.then_some(tool_calls),
                    extra,
                },
                finish_reason: Some(finish_reason.to_owned()),
                extra: Extra::new(),
            });
        }

        if choices.is_empty() {
            // No candidates is how a prompt-level safety block is reported.
            // That is an answer, not an outage: it must not trigger failover.
            let Some(reason) = response.prompt_feedback.and_then(|feedback| feedback.block_reason) else {
                return Err(AdapterError::Decode("the response contained no candidates".to_owned()));
            };
            let mut extra = Extra::new();
            extra.insert("refusal".to_owned(), Value::String(blocked_message(&reason)));
            choices.push(Choice {
                index: 0,
                message: ResponseMessage { role: "assistant".to_owned(), content: None, tool_calls: None, extra },
                finish_reason: Some("content_filter".to_owned()),
                extra: Extra::new(),
            });
        }

        Ok(ChatResponse {
            id: response
                .response_id
                .filter(|id| !id.is_empty())
                .unwrap_or_else(|| format!("chatcmpl-{}", Uuid::now_v7().simple())),
            object: "chat.completion".to_owned(),
            created: now_unix(),
            model: response.model_version.filter(|m| !m.is_empty()).unwrap_or_else(|| target.model.to_owned()),
            choices,
            usage: response.usage_metadata.map(UsageMetadata::to_usage),
            extra: Extra::new(),
        })
    }

    fn stream_translator(&self, target: &ProviderTarget<'_>) -> Box<dyn StreamTranslator> {
        Box::new(GeminiStream {
            id: String::new(),
            model: target.model.to_owned(),
            created: now_unix(),
            started: false,
            tool_calls: 0,
            usage: None,
            done: false,
        })
    }

    /// Errors on the streaming endpoint can arrive as a one-element array.
    fn parse_error(&self, status: u16, body: &[u8]) -> UpstreamError {
        if let Ok(Value::Array(items)) = serde_json::from_slice::<Value>(body)
            && let Some(error) = items.first().and_then(|item| item.get("error"))
        {
            return UpstreamError::from_value(error);
        }
        UpstreamError::from_body(status, body)
    }

    fn models_request(&self, target: &ProviderTarget<'_>) -> Result<UpstreamRequest, AdapterError> {
        Ok(get(format!("{}/models?pageSize=1000", target.base_url), auth(target)?))
    }

    fn parse_models(&self, body: &[u8]) -> Result<Vec<String>, AdapterError> {
        #[derive(Deserialize)]
        struct List {
            #[serde(default)]
            models: Vec<Entry>,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Entry {
            name: String,
            #[serde(default)]
            supported_generation_methods: Option<Vec<String>>,
        }

        let list: List = serde_json::from_slice(body).map_err(|e| AdapterError::Decode(e.to_string()))?;
        let mut models: Vec<String> = list
            .models
            .into_iter()
            // Embedding, imaging and other non-chat models share the listing.
            .filter(|entry| {
                entry
                    .supported_generation_methods
                    .as_ref()
                    .is_none_or(|methods| methods.iter().any(|method| method == "generateContent"))
            })
            .map(|entry| entry.name.strip_prefix("models/").map_or_else(|| entry.name.clone(), str::to_owned))
            .collect();
        models.sort_unstable();
        Ok(models)
    }
}

// ---------------------------------------------------------------------------
// Streaming
// ---------------------------------------------------------------------------

struct GeminiStream {
    id: String,
    model: String,
    created: i64,
    started: bool,
    /// Function calls emitted so far; the next one's OpenAI `index`.
    tool_calls: u32,
    /// Every chunk repeats the running totals; the last one seen wins.
    usage: Option<UsageMetadata>,
    done: bool,
}

impl GeminiStream {
    fn chunk(&self, delta: Delta, finish_reason: Option<String>) -> StreamEvent {
        StreamEvent::Chunk(ChatChunk::single(&self.id, &self.model, self.created, delta, finish_reason))
    }

    fn finish(&mut self, reason: &str, out: &mut Vec<StreamEvent>) {
        self.done = true;
        out.push(self.chunk(Delta::default(), Some(reason.to_owned())));
        if let Some(usage) = self.usage {
            out.push(StreamEvent::Usage(usage.to_usage()));
        }
        out.push(StreamEvent::Done);
    }
}

impl StreamTranslator for GeminiStream {
    fn on_event(&mut self, event: &SseEvent, out: &mut Vec<StreamEvent>) {
        if self.done || event.data.trim().is_empty() {
            return;
        }
        let response: GenerateResponse = match serde_json::from_str(&event.data) {
            Ok(response) => response,
            Err(error) => {
                tracing::debug!(%error, "ignoring unparseable Gemini stream event");
                return;
            }
        };
        if let Some(error) = response.error.as_ref().filter(|e| !e.is_null()) {
            self.done = true;
            out.push(StreamEvent::Error(UpstreamError::from_value(error)));
            return;
        }

        if !self.started {
            self.started = true;
            self.id = response
                .response_id
                .filter(|id| !id.is_empty())
                .unwrap_or_else(|| format!("chatcmpl-{}", Uuid::now_v7().simple()));
            if let Some(version) = response.model_version.filter(|m| !m.is_empty()) {
                self.model = version;
            }
            out.push(self.chunk(Delta::role("assistant"), None));
        }
        if response.usage_metadata.is_some() {
            self.usage = response.usage_metadata;
        }

        let Some(candidate) = response.candidates.into_iter().next() else {
            if let Some(reason) = response.prompt_feedback.and_then(|feedback| feedback.block_reason) {
                let mut delta = Delta::default();
                delta.extra.insert("refusal".to_owned(), Value::String(blocked_message(&reason)));
                out.push(self.chunk(delta, None));
                self.finish("content_filter", out);
            }
            return;
        };

        for part in candidate.content.unwrap_or_default().parts {
            if let Some(call) = part.function_call {
                let call = tool_call(call, part.thought_signature, Some(self.tool_calls));
                self.tool_calls = self.tool_calls.saturating_add(1);
                out.push(self.chunk(Delta::tool_call(call), None));
            } else if let Some(text) = part.text.filter(|text| !text.is_empty()) {
                let delta = if part.thought == Some(true) { Delta::reasoning(text) } else { Delta::text(text) };
                out.push(self.chunk(delta, None));
            }
        }

        if let Some(reason) = candidate.finish_reason {
            match classify_finish(&reason) {
                Finish::Failed => {
                    self.done = true;
                    out.push(StreamEvent::Error(generation_failure(&reason, candidate.finish_message)));
                }
                Finish::Reason("stop") if self.tool_calls > 0 => self.finish("tool_calls", out),
                Finish::Reason(reason) => self.finish(reason, out),
            }
        }
    }

    fn on_end(&mut self, _out: &mut Vec<StreamEvent>) {
        // Completion is the `finishReason` handled above. A connection that
        // closes before one arrives was cut off mid-answer.
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{DeltaContent, ProviderKind, StreamAggregate};

    fn target(model: &'static str) -> ProviderTarget<'static> {
        ProviderTarget {
            kind: ProviderKind::Gemini,
            base_url: "https://generativelanguage.googleapis.com/v1beta",
            api_key: "AIza-test",
            model,
        }
    }

    fn request(value: Value) -> ChatRequest {
        serde_json::from_value(value).unwrap()
    }

    fn translate_for(model: &'static str, value: Value) -> Value {
        let upstream = GeminiAdapter.chat_request(&target(model), &request(value), false).unwrap();
        serde_json::from_slice(upstream.body.as_ref().unwrap()).unwrap()
    }

    fn translate(value: Value) -> Value {
        translate_for("gemini-2.5-flash", value)
    }

    fn parse(value: Value) -> Result<ChatResponse, AdapterError> {
        GeminiAdapter.parse_chat_response(&target("gemini-2.5-flash"), value.to_string().as_bytes())
    }

    fn stream(payloads: &[Value]) -> Vec<StreamEvent> {
        let mut translator = GeminiAdapter.stream_translator(&target("gemini-2.5-flash"));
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

    fn weather_conversation(first_call_extra: Value) -> Value {
        let mut first_call = json!({
            "id": "call_1", "type": "function",
            "function": {"name": "get_weather", "arguments": "{\"city\":\"Oslo\"}"}
        });
        if let (Some(call), Some(extra)) = (first_call.as_object_mut(), first_call_extra.as_object()) {
            call.extend(extra.clone());
        }
        json!({"messages": [
            {"role": "user", "content": "weather in Oslo and Rome?"},
            {"role": "assistant", "content": null, "tool_calls": [
                first_call,
                {"id": "call_2", "type": "function", "function": {"name": "get_weather", "arguments": "{\"city\":\"Rome\"}"}}
            ]},
            {"role": "tool", "tool_call_id": "call_1", "content": "{\"temp_c\":4}"},
            {"role": "tool", "tool_call_id": "call_2", "content": "sunny"},
            {"role": "user", "content": "thanks"}
        ]})
    }

    #[test]
    fn builds_the_documented_request_shape() {
        let upstream = GeminiAdapter
            .chat_request(
                &target("gemini-2.5-flash"),
                &request(json!({"model": "ignored", "messages": [{"role": "user", "content": "hi"}]})),
                false,
            )
            .unwrap();

        assert_eq!(
            upstream.url,
            "https://generativelanguage.googleapis.com/v1beta/models/gemini-2.5-flash:generateContent"
        );
        assert_eq!(upstream.headers["x-goog-api-key"], "AIza-test");
        assert!(upstream.headers["x-goog-api-key"].is_sensitive());
        assert!(upstream.headers.get("authorization").is_none());
        assert!(!upstream.url.contains("AIza"), "the key never goes in the URL");

        let body: Value = serde_json::from_slice(upstream.body.as_ref().unwrap()).unwrap();
        assert_eq!(body, json!({"contents": [{"role": "user", "parts": [{"text": "hi"}]}]}));
    }

    #[test]
    fn streaming_uses_the_sse_variant_of_the_endpoint() {
        let upstream = GeminiAdapter
            .chat_request(
                &target("models/gemini-3-pro-preview"),
                &request(json!({"messages": [{"role": "user", "content": "hi"}]})),
                true,
            )
            .unwrap();
        assert_eq!(
            upstream.url,
            "https://generativelanguage.googleapis.com/v1beta/models/gemini-3-pro-preview:streamGenerateContent?alt=sse"
        );
        assert_eq!(upstream.headers["accept"], "text/event-stream");
    }

    #[test]
    fn model_ids_that_could_rewrite_the_url_are_refused() {
        let body = request(json!({"messages": [{"role": "user", "content": "hi"}]}));
        for model in ["", "models/", "../files", "a/b", "m:generateContent?key=x", "m?alt=sse", "m#frag", "m m", "é"] {
            let result = GeminiAdapter.chat_request(&target(model), &body, false);
            assert!(matches!(result, Err(AdapterError::Unsupported { .. })), "{model:?}");
        }
    }

    #[test]
    fn system_messages_become_the_system_instruction() {
        let body = translate(json!({"messages": [
            {"role": "system", "content": "Channel rules."},
            {"role": "developer", "content": "Be terse."},
            {"role": "user", "content": "hi"},
            {"role": "assistant", "content": "hello"},
            {"role": "user", "content": "again"}
        ]}));
        assert_eq!(body["systemInstruction"], json!({"parts": [{"text": "Channel rules.\n\nBe terse."}]}));
        assert_eq!(
            body["contents"],
            json!([
                {"role": "user", "parts": [{"text": "hi"}]},
                {"role": "model", "parts": [{"text": "hello"}]},
                {"role": "user", "parts": [{"text": "again"}]}
            ])
        );
    }

    #[test]
    fn sampling_and_output_settings_map_to_generation_config() {
        let schema = json!({"type": "object", "properties": {"n": {"type": "integer"}}});
        let body = translate(json!({
            "messages": [{"role": "user", "content": "hi"}],
            "temperature": 0.2, "top_p": 0.9, "max_tokens": 100, "max_completion_tokens": 250,
            "stop": ["A", "", "B", "C", "D", "E", "F"], "seed": 7,
            "response_format": {"type": "json_schema", "json_schema": {"name": "out", "schema": schema}},
            "frequency_penalty": 0.5, "logit_bias": {}
        }));
        assert_eq!(
            body["generationConfig"],
            json!({
                "temperature": 0.2, "topP": 0.9, "maxOutputTokens": 250,
                "stopSequences": ["A", "B", "C", "D", "E"], "seed": 7,
                "responseMimeType": "application/json", "responseJsonSchema": schema
            })
        );

        let plain = translate(json!({
            "messages": [{"role": "user", "content": "hi"}],
            "response_format": {"type": "json_object"}, "seed": 9_000_000_000_i64
        }));
        assert_eq!(plain["generationConfig"], json!({"responseMimeType": "application/json"}));
    }

    #[test]
    fn media_parts_become_inline_or_file_data() {
        let body = translate(json!({"messages": [{"role": "user", "content": [
            {"type": "text", "text": "describe"},
            {"type": "image_url", "image_url": {"url": "data:image/png;base64,iVBOR"}},
            {"type": "image_url", "image_url": "https://example.com/cat.JPG?size=large"},
            {"type": "image_url", "image_url": {"url": "https://example.com/render"}},
            {"type": "input_audio", "input_audio": {"data": "UklGR", "format": "wav"}},
            {"type": "file", "file": {"filename": "a.pdf", "file_data": "data:application/pdf;base64,JVBER"}}
        ]}]}));
        assert_eq!(
            body["contents"][0]["parts"],
            json!([
                {"text": "describe"},
                {"inlineData": {"mimeType": "image/png", "data": "iVBOR"}},
                {"fileData": {"mimeType": "image/jpeg", "fileUri": "https://example.com/cat.JPG?size=large"}},
                {"fileData": {"fileUri": "https://example.com/render"}},
                {"inlineData": {"mimeType": "audio/wav", "data": "UklGR"}},
                {"inlineData": {"mimeType": "application/pdf", "data": "JVBER"}}
            ])
        );
    }

    #[test]
    fn unsupported_content_is_refused_rather_than_dropped() {
        for part in [
            json!({"type": "video_url", "video_url": {"url": "https://example.com/v.mp4"}}),
            json!({"type": "image_url", "image_url": "file:///etc/passwd"}),
            json!({"type": "file", "file": {"file_id": "file-abc"}}),
            json!({"type": "input_audio", "input_audio": {"data": "AAAA", "format": "../wav"}}),
        ] {
            let result = GeminiAdapter.chat_request(
                &target("gemini-2.5-flash"),
                &request(json!({"messages": [{"role": "user", "content": [part.clone()]}]})),
                false,
            );
            assert!(matches!(result, Err(AdapterError::Unsupported { .. })), "{part}");
        }
    }

    #[test]
    fn a_tool_round_trip_is_restructured_into_function_parts() {
        let mut conversation = weather_conversation(json!({}));
        conversation["tools"] = json!([{"type": "function", "function": {
            "name": "get_weather", "description": "Look up weather",
            "parameters": {"type": "object", "properties": {"city": {"type": "string"}}}
        }}, {"type": "function", "function": {"name": "ping"}}]);
        conversation["tool_choice"] = json!("auto");
        let body = translate(conversation);

        assert_eq!(
            body["contents"],
            json!([
                {"role": "user", "parts": [{"text": "weather in Oslo and Rome?"}]},
                {"role": "model", "parts": [
                    {"functionCall": {"id": "call_1", "name": "get_weather", "args": {"city": "Oslo"}}},
                    {"functionCall": {"id": "call_2", "name": "get_weather", "args": {"city": "Rome"}}}
                ]},
                // Results are gathered into one turn, in call order, named
                // after the function the id belongs to...
                {"role": "user", "parts": [
                    {"functionResponse": {"id": "call_1", "name": "get_weather", "response": {"temp_c": 4}}},
                    {"functionResponse": {"id": "call_2", "name": "get_weather", "response": {"result": "sunny"}}}
                ]},
                // ...and the follow-up question stays out of that turn.
                {"role": "user", "parts": [{"text": "thanks"}]}
            ])
        );
        assert_eq!(
            body["tools"],
            json!([{"functionDeclarations": [
                {"name": "get_weather", "description": "Look up weather",
                 "parametersJsonSchema": {"type": "object", "properties": {"city": {"type": "string"}}}},
                {"name": "ping"}
            ]}])
        );
        assert_eq!(body["toolConfig"], json!({"functionCallingConfig": {"mode": "AUTO"}}));
    }

    #[test]
    fn a_signature_returned_by_the_client_is_sent_back_verbatim() {
        let signed = json!({"extra_content": {"google": {"thought_signature": "c2lnbmF0dXJl"}}});
        for model in ["gemini-2.5-flash", "gemini-3-pro-preview"] {
            let body = translate_for(model, weather_conversation(signed.clone()));
            let parts = body["contents"][1]["parts"].as_array().unwrap();
            assert_eq!(parts[0]["thoughtSignature"], "c2lnbmF0dXJl", "{model}");
            assert!(parts[1].get("thoughtSignature").is_none(), "{model}: only the first call is signed");
        }
    }

    #[test]
    fn a_missing_signature_is_bypassed_only_where_the_api_validates_it() {
        for (model, expected) in [
            ("gemini-3-pro-preview", true),
            ("gemini-3.5-flash", true),
            ("gemini-4-pro", true),
            ("gemini-12-ultra", true),
            ("gemini-flash-latest", true),
            ("gemini-2.5-flash", false),
            ("gemini-2.0-flash-lite", false),
            ("gemma-3-27b-it", false),
        ] {
            let body = translate_for(model, weather_conversation(json!({})));
            let parts = body["contents"][1]["parts"].as_array().unwrap();
            let first = parts[0].get("thoughtSignature").and_then(Value::as_str);
            assert_eq!(first, expected.then_some(BYPASS_SIGNATURE), "{model}");
            assert!(parts[1].get("thoughtSignature").is_none(), "{model}: never on later calls");
        }
    }

    #[test]
    fn tool_results_without_a_known_call_fall_back_to_text() {
        let body = translate(json!({"messages": [
            {"role": "user", "content": "hi"},
            {"role": "tool", "tool_call_id": "orphan", "content": "42"},
            {"role": "function", "name": "legacy_lookup", "content": "[1,2]"}
        ]}));
        assert_eq!(
            body["contents"],
            json!([
                {"role": "user", "parts": [{"text": "hi"}, {"text": "[tool result]\n42"}]},
                {"role": "user", "parts": [
                    {"functionResponse": {"name": "legacy_lookup", "response": {"result": [1, 2]}}}
                ]}
            ])
        );
    }

    #[test]
    fn tool_choice_variants_map_onto_calling_modes() {
        let named = json!({"type": "function", "function": {"name": "f"}});
        let mode = |choice: &Value| convert_tool_choice(Some(choice)).map(|c| c["functionCallingConfig"].clone());
        assert_eq!(mode(&json!("none")), Some(json!({"mode": "NONE"})));
        assert_eq!(mode(&json!("required")), Some(json!({"mode": "ANY"})));
        assert_eq!(mode(&named), Some(json!({"mode": "ANY", "allowedFunctionNames": ["f"]})));
        assert_eq!(mode(&json!("sometimes")), None);
        assert_eq!(convert_tool_choice(None), None);

        let without_tools =
            translate(json!({"messages": [{"role": "user", "content": "hi"}], "tool_choice": "required"}));
        assert!(without_tools.get("toolConfig").is_none());
    }

    #[test]
    fn a_conversation_with_only_a_system_prompt_is_refused() {
        let result = GeminiAdapter.chat_request(
            &target("gemini-2.5-flash"),
            &request(json!({"messages": [{"role": "system", "content": "rules"}]})),
            false,
        );
        assert!(matches!(result, Err(AdapterError::Unsupported { .. })));
    }

    #[test]
    fn a_text_response_becomes_a_completion() {
        let response = parse(json!({
            "candidates": [{
                "content": {"role": "model", "parts": [
                    {"text": "Weighing options.", "thought": true},
                    {"text": "Hello"}, {"text": " there", "thoughtSignature": "sig"}
                ]},
                "finishReason": "STOP", "index": 0
            }],
            "usageMetadata": {"promptTokenCount": 100, "candidatesTokenCount": 5, "thoughtsTokenCount": 20,
                              "cachedContentTokenCount": 60, "totalTokenCount": 125},
            "modelVersion": "gemini-2.5-flash-002", "responseId": "resp_1"
        }))
        .unwrap();

        assert_eq!(response.id, "resp_1");
        assert_eq!(response.model, "gemini-2.5-flash-002");
        assert_eq!(response.first_text(), "Hello there");
        assert_eq!(response.first_finish_reason(), Some("stop"));
        assert_eq!(response.choices[0].message.extra[REASONING_KEY], "Weighing options.");

        let usage = response.usage.unwrap();
        assert_eq!(usage.prompt_tokens, 100);
        assert_eq!(usage.completion_tokens, 25, "thinking tokens are completion tokens");
        assert_eq!(usage.total_tokens, 125);
        assert_eq!(usage.extra["completion_tokens_details"], json!({"reasoning_tokens": 20}));
        assert_eq!(usage.extra["prompt_tokens_details"], json!({"cached_tokens": 60}));
    }

    #[test]
    fn function_calls_become_tool_calls_that_carry_their_signature() {
        let response = parse(json!({
            "candidates": [{
                "content": {"role": "model", "parts": [
                    {"functionCall": {"id": "fc_1", "name": "get_weather", "args": {"city": "Oslo"}}, "thoughtSignature": "c2ln"},
                    {"functionCall": {"name": "get_time"}}
                ]},
                "finishReason": "STOP"
            }]
        }))
        .unwrap();

        let message = &response.choices[0].message;
        assert_eq!(message.content, None);
        assert_eq!(response.first_finish_reason(), Some("tool_calls"));
        assert!(response.id.starts_with("chatcmpl-"));
        assert_eq!(response.model, "gemini-2.5-flash");

        let calls = message.tool_calls.as_ref().unwrap();
        assert_eq!(calls[0].id.as_deref(), Some("fc_1"));
        assert_eq!(calls[0].function.as_ref().unwrap().arguments.as_deref(), Some("{\"city\":\"Oslo\"}"));
        assert_eq!(calls[0].extra["extra_content"], json!({"google": {"thought_signature": "c2ln"}}));

        // A call without an id is given one, so that the client can answer it.
        let generated = calls[1].id.as_deref().unwrap();
        assert!(generated.starts_with("call_") && generated.len() > 20);
        assert_eq!(calls[1].function.as_ref().unwrap().arguments.as_deref(), Some("{}"));
        assert!(calls[1].extra.is_empty());
    }

    #[test]
    fn a_response_survives_a_round_trip_back_into_a_request() {
        let response = parse(json!({
            "candidates": [{
                "content": {"parts": [
                    {"functionCall": {"id": "fc_1", "name": "get_weather", "args": {"city": "Oslo"}}, "thoughtSignature": "c2ln"}
                ]},
                "finishReason": "STOP"
            }]
        }))
        .unwrap();

        // What an OpenAI client does next: echo the assistant message and
        // append the tool result.
        let assistant = serde_json::to_value(&response.choices[0].message).unwrap();
        let body = translate_for(
            "gemini-3-pro-preview",
            json!({"messages": [
                {"role": "user", "content": "weather?"},
                assistant,
                {"role": "tool", "tool_call_id": "fc_1", "content": "{\"temp_c\":4}"}
            ]}),
        );
        assert_eq!(
            body["contents"][1],
            json!({"role": "model", "parts": [
                {"functionCall": {"id": "fc_1", "name": "get_weather", "args": {"city": "Oslo"}}, "thoughtSignature": "c2ln"}
            ]})
        );
        assert_eq!(
            body["contents"][2]["parts"][0]["functionResponse"],
            json!({"id": "fc_1", "name": "get_weather", "response": {"temp_c": 4}})
        );
    }

    #[test]
    fn finish_reasons_map_onto_openai_values() {
        for (reason, expected) in [
            ("STOP", "stop"),
            ("OTHER", "stop"),
            ("SOMETHING_NEW", "stop"),
            ("MAX_TOKENS", "length"),
            ("SAFETY", "content_filter"),
            ("RECITATION", "content_filter"),
            ("PROHIBITED_CONTENT", "content_filter"),
        ] {
            let response =
                parse(json!({"candidates": [{"content": {"parts": [{"text": "x"}]}, "finishReason": reason}]}));
            assert_eq!(response.unwrap().first_finish_reason(), Some(expected), "{reason}");
        }
    }

    #[test]
    fn a_blocked_prompt_is_a_refusal_not_an_outage() {
        let response =
            parse(json!({"promptFeedback": {"blockReason": "SAFETY"}, "usageMetadata": {"promptTokenCount": 9}}))
                .unwrap();
        assert_eq!(response.first_finish_reason(), Some("content_filter"));
        assert_eq!(response.choices[0].message.content, None);
        assert!(response.choices[0].message.extra["refusal"].as_str().unwrap().contains("SAFETY"));
        assert_eq!(response.usage.unwrap().prompt_tokens, 9);
    }

    #[test]
    fn unusable_responses_are_errors() {
        assert!(matches!(parse(json!({})), Err(AdapterError::Decode(_))));
        assert!(matches!(
            GeminiAdapter.parse_chat_response(&target("gemini-2.5-flash"), b"<html>"),
            Err(AdapterError::Decode(_))
        ));

        match parse(json!({"error": {"code": 503, "message": "The model is overloaded.", "status": "UNAVAILABLE"}})) {
            Err(AdapterError::Upstream(error)) => assert_eq!(error.kind.as_deref(), Some("UNAVAILABLE")),
            other => panic!("expected an upstream error, got {other:?}"),
        }

        match parse(
            json!({"candidates": [{"finishReason": "MALFORMED_FUNCTION_CALL", "finishMessage": "Malformed function call: print("}]}),
        ) {
            Err(AdapterError::Upstream(error)) => {
                assert_eq!(error.kind.as_deref(), Some("MALFORMED_FUNCTION_CALL"));
                assert!(error.message.starts_with("Malformed function call"));
            }
            other => panic!("expected an upstream error, got {other:?}"),
        }
    }

    #[test]
    fn a_text_stream_is_translated_chunk_by_chunk() {
        let out = stream(&[
            json!({"candidates": [{"content": {"role": "model", "parts": [{"text": "Hel"}]}}],
                   "usageMetadata": {"promptTokenCount": 8}, "modelVersion": "gemini-2.5-flash-002", "responseId": "r1"}),
            json!({"candidates": [{"content": {"parts": [{"text": "considering", "thought": true}]}}], "responseId": "r1"}),
            json!({"candidates": [{"content": {"parts": [{"text": "lo"}]}, "finishReason": "STOP"}],
                   "usageMetadata": {"promptTokenCount": 8, "candidatesTokenCount": 2, "thoughtsTokenCount": 3}}),
        ]);

        let seen = chunks(&out);
        assert_eq!(seen.len(), 5, "role, text, reasoning, text, finish");
        assert!(seen.iter().all(|c| c.id == "r1" && c.model == "gemini-2.5-flash-002"));
        assert_eq!(seen[0].choices[0].delta.role.as_deref(), Some("assistant"));
        assert!(!seen[0].choices[0].delta.has_output());
        assert_eq!(seen[1].choices[0].delta.content, Some(DeltaContent::Text("Hel".into())));
        assert_eq!(seen[2].choices[0].delta.reasoning_text(), Some("considering"));
        assert_eq!(seen[3].choices[0].delta.content, Some(DeltaContent::Text("lo".into())));
        assert_eq!(seen[4].choices[0].finish_reason.as_deref(), Some("stop"));

        assert!(
            matches!(&out[out.len() - 2], StreamEvent::Usage(u) if u.prompt_tokens == 8 && u.completion_tokens == 5)
        );
        assert_eq!(out.last(), Some(&StreamEvent::Done));
    }

    #[test]
    fn streamed_function_calls_reassemble_for_an_openai_client() {
        let out = stream(&[
            json!({"candidates": [{"content": {"parts": [{"text": "Checking."}]}}], "responseId": "r2"}),
            json!({"candidates": [{"content": {"parts": [
                {"functionCall": {"id": "fc_a", "name": "f", "args": {"a": 1}}, "thoughtSignature": "c2ln"},
                {"functionCall": {"id": "fc_b", "name": "g", "args": {}}}
            ]}, "finishReason": "STOP"}], "usageMetadata": {"promptTokenCount": 4, "candidatesTokenCount": 9}}),
            json!({"candidates": [{"content": {"parts": [{"text": "ignored after the end"}]}}]}),
        ]);

        let mut aggregate = StreamAggregate::new(4096);
        for chunk in chunks(&out) {
            aggregate.observe(chunk);
        }
        let response = aggregate.into_response();
        assert_eq!(response.first_text(), "Checking.");
        assert_eq!(response.first_finish_reason(), Some("tool_calls"));

        let calls = response.choices[0].message.tool_calls.as_ref().unwrap();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].id.as_deref(), Some("fc_a"));
        assert_eq!(calls[0].function.as_ref().unwrap().arguments.as_deref(), Some("{\"a\":1}"));
        assert_eq!(calls[1].id.as_deref(), Some("fc_b"));
        assert_eq!(calls[1].function.as_ref().unwrap().name.as_deref(), Some("g"));

        // The signature has to reach the client on the wire, not just in logs.
        let wire = serde_json::to_value(chunks(&out)[2]).unwrap();
        assert_eq!(
            wire["choices"][0]["delta"]["tool_calls"][0]["extra_content"],
            json!({"google": {"thought_signature": "c2ln"}})
        );
        assert_eq!(out.last(), Some(&StreamEvent::Done));
    }

    #[test]
    fn a_stream_cut_before_a_finish_reason_is_not_reported_as_done() {
        let out = stream(&[
            json!({"candidates": [{"content": {"parts": [{"text": "par"}]}}], "usageMetadata": {"promptTokenCount": 3}}),
        ]);
        assert_eq!(chunks(&out).len(), 2);
        assert!(!out.contains(&StreamEvent::Done));
        assert!(!out.iter().any(|e| matches!(e, StreamEvent::Usage(_))));
    }

    #[test]
    fn stream_failures_are_reported_in_band() {
        let out = stream(&[
            json!({"candidates": [{"content": {"parts": [{"text": "par"}]}}]}),
            json!({"error": {"code": 503, "message": "The model is overloaded.", "status": "UNAVAILABLE"}}),
            json!({"candidates": [{"content": {"parts": [{"text": "late"}]}}]}),
        ]);
        assert_eq!(out.len(), 3);
        assert!(matches!(&out[2], StreamEvent::Error(e) if e.kind.as_deref() == Some("UNAVAILABLE")));

        let broken = stream(&[json!({"candidates": [{"finishReason": "MALFORMED_FUNCTION_CALL"}]})]);
        assert!(
            matches!(broken.last(), Some(StreamEvent::Error(e)) if e.kind.as_deref() == Some("MALFORMED_FUNCTION_CALL"))
        );
        assert!(!broken.contains(&StreamEvent::Done));
    }

    #[test]
    fn a_blocked_prompt_ends_the_stream_with_a_content_filter() {
        let out = stream(&[
            json!({"promptFeedback": {"blockReason": "PROHIBITED_CONTENT"}, "usageMetadata": {"promptTokenCount": 5}}),
        ]);
        let seen = chunks(&out);
        assert_eq!(seen.last().unwrap().choices[0].finish_reason.as_deref(), Some("content_filter"));
        assert!(seen[1].choices[0].delta.extra["refusal"].as_str().unwrap().contains("PROHIBITED_CONTENT"));
        assert_eq!(out.last(), Some(&StreamEvent::Done));
    }

    #[test]
    fn errors_are_read_from_both_body_shapes() {
        let object = br#"{"error":{"code":429,"message":"Quota exceeded","status":"RESOURCE_EXHAUSTED"}}"#;
        let array = br#"[{"error":{"code":400,"message":"API key not valid","status":"INVALID_ARGUMENT"}}]"#;
        assert_eq!(GeminiAdapter.parse_error(429, object).kind.as_deref(), Some("RESOURCE_EXHAUSTED"));
        assert_eq!(GeminiAdapter.parse_error(400, array).message, "API key not valid");
    }

    #[test]
    fn only_chat_capable_models_are_listed() {
        let request = GeminiAdapter.models_request(&target("unused")).unwrap();
        assert_eq!(request.url, "https://generativelanguage.googleapis.com/v1beta/models?pageSize=1000");
        assert_eq!(request.headers["x-goog-api-key"], "AIza-test");

        let body = json!({"models": [
            {"name": "models/gemini-3-pro-preview", "supportedGenerationMethods": ["generateContent", "countTokens"]},
            {"name": "models/gemini-embedding-001", "supportedGenerationMethods": ["embedContent"]},
            {"name": "models/gemini-2.5-flash"}
        ]});
        assert_eq!(
            GeminiAdapter.parse_models(body.to_string().as_bytes()).unwrap(),
            ["gemini-2.5-flash", "gemini-3-pro-preview"]
        );
    }
}
