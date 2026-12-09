//! The OpenAI chat-completions dialect: OpenAI itself, OpenRouter, OmniRouter
//! and any custom OpenAI-compatible endpoint.
//!
//! Since the canonical format is this dialect, translation is mostly the
//! identity. What the adapter adds is the per-vendor handling that makes a
//! request written for one of them work on the others.

use http::header::AUTHORIZATION;
use serde::Serialize;
use serde_json::Value;

use super::{
    AdapterError, ProviderAdapter, ProviderTarget, StreamEvent, StreamTranslator, UpstreamError, UpstreamRequest, get,
    json_headers, post_json, secret_header,
};
use crate::model::{
    ChatChunk, ChatMessage, ChatRequest, ChatResponse, Extra, ProviderKind, StopSequences, StreamOptions,
    ToolDefinition,
};
use crate::sse::SseEvent;

#[derive(Debug)]
pub struct OpenAiCompatAdapter;

/// The request as sent upstream. Borrows everything from the canonical
/// request, so a failover attempt costs one serialisation and no clones.
#[derive(Serialize)]
struct WireRequest<'a> {
    model: &'a str,
    messages: &'a [ChatMessage],
    #[serde(skip_serializing_if = "Option::is_none")]
    stream: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stream_options: Option<StreamOptions>,
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    top_p: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_completion_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stop: Option<&'a StopSequences>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tools: Option<&'a [ToolDefinition]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_choice: Option<&'a Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    parallel_tool_calls: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    response_format: Option<&'a Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    user: Option<&'a str>,
    #[serde(flatten)]
    extra: &'a Extra,
}

fn bearer(target: &ProviderTarget<'_>) -> Result<(http::HeaderName, http::HeaderValue), AdapterError> {
    Ok((AUTHORIZATION, secret_header(&format!("Bearer {}", target.api_key))?))
}

/// Decides what `stream_options` to send.
///
/// The gateway needs the trailing usage chunk to record token counts, so it
/// asks for one even when the client did not (the server then withholds that
/// chunk from clients that did not ask). Custom endpoints are the exception:
/// some reject unknown parameters outright, and failing a working request to
/// obtain a statistic is the wrong trade.
fn stream_options_for(kind: ProviderKind, client: Option<&StreamOptions>) -> Option<StreamOptions> {
    if kind == ProviderKind::Custom {
        return client.cloned();
    }
    let mut options = client.cloned().unwrap_or_default();
    options.include_usage = Some(true);
    Some(options)
}

impl ProviderAdapter for OpenAiCompatAdapter {
    fn chat_request(
        &self,
        target: &ProviderTarget<'_>,
        request: &ChatRequest,
        stream: bool,
    ) -> Result<UpstreamRequest, AdapterError> {
        // OpenAI deprecated `max_tokens` and its reasoning models reject it;
        // `max_completion_tokens` is accepted across its chat models. Other
        // OpenAI-compatible servers often know only the old name, so the
        // rewrite is limited to OpenAI itself.
        let (max_tokens, max_completion_tokens) = match (target.kind, request.max_completion_tokens) {
            (ProviderKind::OpenAi, None) => (None, request.max_tokens),
            (_, explicit) => (request.max_tokens, explicit),
        };

        let wire = WireRequest {
            model: target.model,
            messages: &request.messages,
            // An explicit `stream: false` is preserved; an absent field stays absent.
            stream: if stream { Some(true) } else { request.stream.map(|_| false) },
            // `stream_options` is only legal on streaming requests.
            stream_options: if stream {
                stream_options_for(target.kind, request.stream_options.as_ref())
            } else {
                None
            },
            temperature: request.temperature,
            top_p: request.top_p,
            max_tokens,
            max_completion_tokens,
            stop: request.stop.as_ref(),
            tools: request.tools.as_deref(),
            tool_choice: request.tool_choice.as_ref(),
            parallel_tool_calls: request.parallel_tool_calls,
            response_format: request.response_format.as_ref(),
            user: request.user.as_deref(),
            extra: &request.extra,
        };

        post_json(format!("{}/chat/completions", target.base_url), json_headers(stream), bearer(target)?, &wire)
    }

    fn parse_chat_response(&self, _target: &ProviderTarget<'_>, body: &[u8]) -> Result<ChatResponse, AdapterError> {
        let response: ChatResponse = serde_json::from_slice(body).map_err(|e| AdapterError::Decode(e.to_string()))?;

        // Aggregators sometimes answer 200 with an error object when *their*
        // upstream failed. Surfacing it as an error lets the gateway fail over.
        if let Some(error) = response.extra.get("error").filter(|e| !e.is_null()) {
            return Err(AdapterError::Upstream(UpstreamError::from_value(error)));
        }
        if response.choices.is_empty() {
            return Err(AdapterError::Decode("response contains no choices".to_owned()));
        }
        Ok(response)
    }

    fn stream_translator(&self, _target: &ProviderTarget<'_>) -> Box<dyn StreamTranslator> {
        Box::new(OpenAiStream::default())
    }

    fn probe_request(&self, target: &ProviderTarget<'_>) -> Result<UpstreamRequest, AdapterError> {
        // OpenRouter's model list is public, so listing models would "succeed"
        // with any key. The key-info endpoint actually authenticates.
        if target.kind == ProviderKind::OpenRouter {
            return Ok(get(format!("{}/key", target.base_url), bearer(target)?));
        }
        self.models_request(target)
    }

    fn models_request(&self, target: &ProviderTarget<'_>) -> Result<UpstreamRequest, AdapterError> {
        Ok(get(format!("{}/models", target.base_url), bearer(target)?))
    }

    fn parse_models(&self, body: &[u8]) -> Result<Vec<String>, AdapterError> {
        let value: Value = serde_json::from_slice(body).map_err(|e| AdapterError::Decode(e.to_string()))?;
        // `{"data": [...]}` is the OpenAI shape; a bare array and
        // `{"models": [...]}` are seen from compatible servers.
        let entries = value
            .get("data")
            .or_else(|| value.get("models"))
            .unwrap_or(&value)
            .as_array()
            .ok_or_else(|| AdapterError::Decode("model list is not an array".to_owned()))?;

        let mut models: Vec<String> = entries
            .iter()
            .filter_map(|entry| match entry {
                Value::String(id) => Some(id.clone()),
                Value::Object(fields) => ["id", "name", "model"]
                    .iter()
                    .find_map(|key| fields.get(*key).and_then(Value::as_str))
                    .map(str::to_owned),
                _ => None,
            })
            .filter(|id| !id.is_empty())
            .collect();
        models.sort_unstable();
        models.dedup();
        Ok(models)
    }
}

#[derive(Default)]
struct OpenAiStream {
    done: bool,
    /// Set once any choice reports a finish reason. Lets a server that omits
    /// the `[DONE]` sentinel still be recognised as having completed.
    finished: bool,
}

impl StreamTranslator for OpenAiStream {
    fn on_event(&mut self, event: &SseEvent, out: &mut Vec<StreamEvent>) {
        let data = event.data.trim();
        if data.is_empty() || self.done {
            return;
        }
        if data == "[DONE]" {
            self.done = true;
            out.push(StreamEvent::Done);
            return;
        }

        let mut chunk: ChatChunk = match serde_json::from_str(data) {
            Ok(chunk) => chunk,
            Err(error) => {
                // Not fatal: some servers interleave non-chunk payloads.
                tracing::debug!(%error, "ignoring unparseable stream payload");
                return;
            }
        };

        if let Some(error) = chunk.extra.get("error").filter(|e| !e.is_null()) {
            self.done = true;
            out.push(StreamEvent::Error(UpstreamError::from_value(error)));
            return;
        }

        let usage = chunk.usage.take();
        if !chunk.choices.is_empty() {
            self.finished |= chunk.choices.iter().any(|c| c.finish_reason.is_some());
            out.push(StreamEvent::Chunk(chunk));
        }
        if let Some(usage) = usage {
            out.push(StreamEvent::Usage(usage));
        }
    }

    fn on_end(&mut self, out: &mut Vec<StreamEvent>) {
        if !self.done && self.finished {
            self.done = true;
            out.push(StreamEvent::Done);
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::adapter::adapter_for;

    fn target(kind: ProviderKind) -> ProviderTarget<'static> {
        ProviderTarget { kind, base_url: "https://api.example.test/v1", api_key: "sk-test", model: "upstream-model" }
    }

    fn request(value: Value) -> ChatRequest {
        serde_json::from_value(value).unwrap()
    }

    fn body(upstream: &UpstreamRequest) -> Value {
        serde_json::from_slice(upstream.body.as_ref().unwrap()).unwrap()
    }

    fn events(translator: &mut dyn StreamTranslator, payloads: &[&str]) -> Vec<StreamEvent> {
        let mut out = Vec::new();
        for payload in payloads {
            translator.on_event(&SseEvent { event: None, data: (*payload).to_owned() }, &mut out);
        }
        out
    }

    #[test]
    fn forwards_the_request_with_only_the_model_replaced() {
        let original = json!({
            "model": "client-alias",
            "messages": [{"role": "user", "content": "hi"}],
            "temperature": 0.5,
            "seed": 11,
            "tools": [{"type": "function", "function": {"name": "f", "parameters": {"type": "object"}}}],
            "tool_choice": "auto",
            "provider": {"order": ["anthropic"]}
        });
        let upstream = OpenAiCompatAdapter
            .chat_request(&target(ProviderKind::OpenRouter), &request(original.clone()), false)
            .unwrap();

        let mut expected = original;
        expected["model"] = json!("upstream-model");
        assert_eq!(body(&upstream), expected);
        assert_eq!(upstream.url, "https://api.example.test/v1/chat/completions");
        assert_eq!(upstream.headers["authorization"], "Bearer sk-test");
        assert!(upstream.headers["authorization"].is_sensitive());
        assert_eq!(upstream.headers["accept"], "application/json");
    }

    #[test]
    fn streaming_requests_ask_for_usage_and_keep_client_options() {
        let upstream = OpenAiCompatAdapter
            .chat_request(
                &target(ProviderKind::OpenAi),
                &request(json!({
                    "messages": [{"role": "user", "content": "hi"}],
                    "stream": true,
                    "stream_options": {"include_usage": false, "include_obfuscation": false}
                })),
                true,
            )
            .unwrap();
        let sent = body(&upstream);
        assert_eq!(sent["stream"], true);
        assert_eq!(sent["stream_options"], json!({"include_usage": true, "include_obfuscation": false}));
        assert_eq!(upstream.headers["accept"], "text/event-stream");
    }

    #[test]
    fn custom_endpoints_are_not_sent_parameters_the_client_did_not_send() {
        let upstream = OpenAiCompatAdapter
            .chat_request(
                &target(ProviderKind::Custom),
                &request(json!({"messages": [{"role": "user", "content": "hi"}], "stream": true})),
                true,
            )
            .unwrap();
        let sent = body(&upstream);
        assert_eq!(sent["stream"], true);
        assert!(sent.get("stream_options").is_none());
    }

    #[test]
    fn non_streaming_requests_never_carry_stream_options() {
        let upstream = OpenAiCompatAdapter
            .chat_request(
                &target(ProviderKind::OpenAi),
                &request(json!({
                    "messages": [{"role": "user", "content": "hi"}],
                    "stream": false,
                    "stream_options": {"include_usage": true}
                })),
                false,
            )
            .unwrap();
        let sent = body(&upstream);
        assert_eq!(sent["stream"], false);
        assert!(sent.get("stream_options").is_none());
    }

    #[test]
    fn max_tokens_is_renamed_for_openai_only() {
        let req = request(json!({"messages": [{"role": "user", "content": "hi"}], "max_tokens": 256}));

        let openai = body(&OpenAiCompatAdapter.chat_request(&target(ProviderKind::OpenAi), &req, false).unwrap());
        assert_eq!(openai["max_completion_tokens"], 256);
        assert!(openai.get("max_tokens").is_none());

        for kind in [ProviderKind::OpenRouter, ProviderKind::OmniRouter, ProviderKind::Custom] {
            let other = body(&OpenAiCompatAdapter.chat_request(&target(kind), &req, false).unwrap());
            assert_eq!(other["max_tokens"], 256, "{kind}");
            assert!(other.get("max_completion_tokens").is_none(), "{kind}");
        }
    }

    #[test]
    fn an_explicit_max_completion_tokens_is_left_alone() {
        let req = request(json!({
            "messages": [{"role": "user", "content": "hi"}],
            "max_tokens": 256,
            "max_completion_tokens": 512
        }));
        let sent = body(&OpenAiCompatAdapter.chat_request(&target(ProviderKind::OpenAi), &req, false).unwrap());
        assert_eq!(sent["max_tokens"], 256);
        assert_eq!(sent["max_completion_tokens"], 512);
    }

    #[test]
    fn a_two_hundred_with_an_error_body_is_an_error() {
        let result = OpenAiCompatAdapter.parse_chat_response(
            &target(ProviderKind::OpenRouter),
            br#"{"error":{"message":"Provider returned error","code":502}}"#,
        );
        match result {
            Err(AdapterError::Upstream(error)) => assert_eq!(error.message, "Provider returned error"),
            other => panic!("expected an upstream error, got {other:?}"),
        }
    }

    #[test]
    fn a_response_without_choices_is_malformed() {
        let adapter = OpenAiCompatAdapter;
        let t = target(ProviderKind::Custom);
        assert!(matches!(adapter.parse_chat_response(&t, b"{}"), Err(AdapterError::Decode(_))));
        assert!(matches!(adapter.parse_chat_response(&t, b"<html>"), Err(AdapterError::Decode(_))));
    }

    #[test]
    fn vendor_response_fields_pass_through() {
        let raw = json!({
            "id": "gen-1", "object": "chat.completion", "created": 1, "model": "x",
            "provider": "DeepInfra", "system_fingerprint": "fp_1",
            "choices": [{"index": 0, "finish_reason": "stop", "logprobs": null,
                         "message": {"role": "assistant", "content": "hi", "reasoning": "because"}}],
            "usage": {"prompt_tokens": 1, "completion_tokens": 2, "total_tokens": 3, "cost": 0.0001}
        });
        let parsed = OpenAiCompatAdapter
            .parse_chat_response(&target(ProviderKind::OpenRouter), raw.to_string().as_bytes())
            .unwrap();
        assert_eq!(serde_json::to_value(&parsed).unwrap(), raw);
    }

    #[test]
    fn stream_usage_is_split_out_of_the_chunks() {
        let mut translator = OpenAiCompatAdapter.stream_translator(&target(ProviderKind::OpenAi));
        let out = events(
            translator.as_mut(),
            &[
                r#"{"id":"c","model":"m","choices":[{"index":0,"delta":{"role":"assistant","content":""}}],"usage":null}"#,
                r#"{"id":"c","model":"m","choices":[{"index":0,"delta":{"content":"Hi"}}],"usage":null}"#,
                r#"{"id":"c","model":"m","choices":[{"index":0,"delta":{},"finish_reason":"stop"}],"usage":null}"#,
                r#"{"id":"c","model":"m","choices":[],"usage":{"prompt_tokens":4,"completion_tokens":1,"total_tokens":5}}"#,
                "[DONE]",
            ],
        );

        assert_eq!(out.len(), 5);
        assert!(matches!(&out[0], StreamEvent::Chunk(c) if c.usage.is_none()));
        assert!(matches!(&out[1], StreamEvent::Chunk(c) if c.choices[0].delta.has_output()));
        assert!(matches!(&out[2], StreamEvent::Chunk(c) if c.choices[0].finish_reason.as_deref() == Some("stop")));
        assert!(matches!(&out[3], StreamEvent::Usage(u) if u.total_tokens == 5), "usage-only chunk is not forwarded");
        assert_eq!(out[4], StreamEvent::Done);
    }

    #[test]
    fn usage_attached_to_a_content_chunk_is_detached() {
        let mut translator = OpenAiCompatAdapter.stream_translator(&target(ProviderKind::Custom));
        let out = events(
            translator.as_mut(),
            &[
                r#"{"choices":[{"index":0,"delta":{},"finish_reason":"stop"}],"usage":{"prompt_tokens":2,"completion_tokens":3,"total_tokens":5}}"#,
            ],
        );
        assert!(matches!(&out[0], StreamEvent::Chunk(c) if c.usage.is_none()));
        assert!(matches!(&out[1], StreamEvent::Usage(u) if u.completion_tokens == 3));
    }

    #[test]
    fn an_in_band_error_ends_the_stream() {
        let mut translator = OpenAiCompatAdapter.stream_translator(&target(ProviderKind::OpenRouter));
        let out = events(
            translator.as_mut(),
            &[
                r#"{"choices":[{"index":0,"delta":{"content":"par"}}]}"#,
                r#"{"error":{"message":"upstream overloaded","code":503},"choices":[{"index":0,"delta":{},"finish_reason":"error"}]}"#,
                r#"{"choices":[{"index":0,"delta":{"content":"ignored"}}]}"#,
            ],
        );
        assert_eq!(out.len(), 2);
        assert!(matches!(&out[1], StreamEvent::Error(e) if e.message == "upstream overloaded"));
    }

    #[test]
    fn junk_payloads_are_skipped() {
        let mut translator = OpenAiCompatAdapter.stream_translator(&target(ProviderKind::Custom));
        let out = events(translator.as_mut(), &["", "   ", "not json", r#"{"choices":[{"delta":{"content":"ok"}}]}"#]);
        assert_eq!(out.len(), 1);
    }

    #[test]
    fn a_stream_that_closes_without_the_sentinel_is_done_only_if_it_finished() {
        let adapter = OpenAiCompatAdapter;
        let t = target(ProviderKind::Custom);

        let mut finished = adapter.stream_translator(&t);
        let mut out = events(finished.as_mut(), &[r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#]);
        finished.on_end(&mut out);
        assert_eq!(out.last(), Some(&StreamEvent::Done));

        let mut cut_off = adapter.stream_translator(&t);
        let mut out = events(cut_off.as_mut(), &[r#"{"choices":[{"delta":{"content":"par"}}]}"#]);
        cut_off.on_end(&mut out);
        assert!(!out.contains(&StreamEvent::Done), "a truncated stream must not look complete");
    }

    #[test]
    fn done_is_reported_once() {
        let mut translator = OpenAiCompatAdapter.stream_translator(&target(ProviderKind::OpenAi));
        let mut out = events(translator.as_mut(), &["[DONE]", "[DONE]"]);
        translator.on_end(&mut out);
        assert_eq!(out, [StreamEvent::Done]);
    }

    #[test]
    fn openrouter_is_probed_with_an_endpoint_that_authenticates() {
        let probe = adapter_for(ProviderKind::OpenRouter).probe_request(&target(ProviderKind::OpenRouter)).unwrap();
        assert_eq!(probe.url, "https://api.example.test/v1/key");
        let probe = adapter_for(ProviderKind::OpenAi).probe_request(&target(ProviderKind::OpenAi)).unwrap();
        assert_eq!(probe.url, "https://api.example.test/v1/models");
        assert_eq!(probe.method, http::Method::GET);
    }

    #[test]
    fn model_lists_are_read_from_every_common_shape() {
        let adapter = OpenAiCompatAdapter;
        assert_eq!(
            adapter.parse_models(br#"{"object":"list","data":[{"id":"b"},{"id":"a"},{"id":"a"}]}"#).unwrap(),
            ["a", "b"]
        );
        assert_eq!(adapter.parse_models(br#"{"models":[{"name":"llama3"}]}"#).unwrap(), ["llama3"]);
        assert_eq!(adapter.parse_models(br#"["x","y"]"#).unwrap(), ["x", "y"]);
        assert!(adapter.parse_models(br#"{"data":"nope"}"#).is_err());
    }
}
