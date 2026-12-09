//! Each vendor is spoken to in its own wire format and answered in OpenAI's.

use http::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::common::{Mock, Reply, TestGateway, stream_text};

const PROMPT: &str = "Answer in French.";

/// One provider of `kind` behind a channel that injects [`PROMPT`].
async fn channel(gateway: &TestGateway, kind: &str, base_url: &str, model: &str) -> String {
    let provider = gateway.provider(kind, kind, base_url).await;
    let body = json!({
        "name": kind,
        "system_prompt": PROMPT,
        "routes": [{"provider_id": provider, "model": model}],
    });
    gateway.channel(body).await.1
}

fn request() -> Value {
    json!({
        "model": "client-model",
        "messages": [{"role": "user", "content": "Good morning"}],
        "temperature": 0.25,
        "max_tokens": 64,
    })
}

fn sse(events: &[Value]) -> String {
    events.iter().map(|event| format!("data: {event}\n\n")).collect()
}

fn chunks(events: &[String]) -> Vec<Value> {
    events.iter().filter_map(|data| serde_json::from_str(data).ok()).collect()
}

// ---------------------------------------------------------------------------
// Anthropic
// ---------------------------------------------------------------------------

#[sqlx::test(migrations = "../../migrations")]
async fn anthropic_is_spoken_to_in_the_messages_format(pool: PgPool) {
    let mock = Mock::start(vec![Reply::json(json!({
        "id": "msg_01",
        "type": "message",
        "role": "assistant",
        "model": "claude-test-20260101",
        "content": [{"type": "text", "text": "Bonjour"}],
        "stop_reason": "end_turn",
        "usage": {"input_tokens": 9, "output_tokens": 4},
    }))])
    .await;
    let gateway = TestGateway::start(pool).await;
    let key = channel(&gateway, "anthropic", &mock.url("/v1"), "claude-test").await;

    let (status, headers, body) = gateway.chat_json(&key, request()).await;

    let upstream = mock.last();
    assert_eq!(upstream.path, "/v1/messages");
    assert_eq!(upstream.header("x-api-key"), Some("sk-anthropic-secret"));
    assert_eq!(upstream.header("anthropic-version"), Some("2026-10-21"));
    assert!(upstream.header("authorization").is_none());
    assert_eq!(
        upstream.body,
        json!({
            "model": "claude-test",
            "max_tokens": 64,
            // The channel prompt travels in Anthropic's own top-level field.
            "system": PROMPT,
            "messages": [{"role": "user", "content": [{"type": "text", "text": "Good morning"}]}],
        })
    );

    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["x-aidigest-provider"], "anthropic");
    assert_eq!(body["object"], "chat.completion");
    assert_eq!(body["id"], "msg_01");
    assert_eq!(body["model"], "claude-test-20260101");
    assert_eq!(body["choices"][0]["message"], json!({"role": "assistant", "content": "Bonjour"}));
    assert_eq!(body["choices"][0]["finish_reason"], "stop");
    assert_eq!(body["usage"], json!({"prompt_tokens": 9, "completion_tokens": 4, "total_tokens": 13}));

    let log = gateway.last_log(1).await;
    assert_eq!(log["provider_kind"], "anthropic");
    assert_eq!(log["upstream_body"]["system"], PROMPT);
    assert_eq!(log["total_tokens"], 13);
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_anthropic_stream_becomes_openai_chunks(pool: PgPool) {
    let text_delta =
        |text: &str| json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": text}});
    let mock = Mock::start(vec![Reply::sse(sse(&[
        json!({"type": "message_start", "message": {
            "id": "msg_02", "type": "message", "role": "assistant", "model": "claude-test-20260101",
            "content": [], "usage": {"input_tokens": 9, "output_tokens": 1},
        }}),
        json!({"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}}),
        json!({"type": "ping"}),
        text_delta("Bon"),
        text_delta("jour"),
        json!({"type": "content_block_stop", "index": 0}),
        json!({"type": "message_delta", "delta": {"stop_reason": "end_turn"}, "usage": {"output_tokens": 4}}),
        json!({"type": "message_stop"}),
    ]))])
    .await;
    let gateway = TestGateway::start(pool).await;
    let key = channel(&gateway, "anthropic", &mock.url("/v1"), "claude-test").await;

    let mut body = request();
    body["stream_options"] = json!({"include_usage": true});
    let (status, _, events) = gateway.chat_stream(&key, body).await;

    assert_eq!(mock.last().body["stream"], true);
    assert_eq!(mock.last().header("accept"), Some("text/event-stream"));

    assert_eq!(status, StatusCode::OK);
    let chunks = chunks(&events);
    assert!(chunks.iter().all(|chunk| chunk["object"] == "chat.completion.chunk" && chunk["id"] == "msg_02"));
    assert_eq!(chunks[0]["choices"][0]["delta"]["role"], "assistant");
    assert_eq!(stream_text(&events), "Bonjour");
    assert_eq!(chunks[chunks.len() - 2]["choices"][0]["finish_reason"], "stop");
    assert_eq!(
        chunks[chunks.len() - 1]["usage"],
        json!({"prompt_tokens": 9, "completion_tokens": 4, "total_tokens": 13})
    );
    assert_eq!(events.last().map(String::as_str), Some("[DONE]"));

    let log = gateway.last_log(1).await;
    assert_eq!(log["response_preview"], "Bonjour");
    assert_eq!(log["total_tokens"], 13);
    assert!(log["ttft_ms"].is_i64());
}

// ---------------------------------------------------------------------------
// Gemini
// ---------------------------------------------------------------------------

#[sqlx::test(migrations = "../../migrations")]
async fn gemini_is_spoken_to_in_the_generate_content_format(pool: PgPool) {
    let mock = Mock::start(vec![Reply::json(json!({
        "candidates": [{"content": {"role": "model", "parts": [{"text": "Bonjour"}]}, "finishReason": "STOP"}],
        "usageMetadata": {"promptTokenCount": 5, "candidatesTokenCount": 2, "totalTokenCount": 7},
        "modelVersion": "gemini-test-001",
        "responseId": "resp_1",
    }))])
    .await;
    let gateway = TestGateway::start(pool).await;
    let key = channel(&gateway, "gemini", &mock.url("/v1beta"), "gemini-test").await;

    let (status, _, body) = gateway.chat_json(&key, request()).await;

    let upstream = mock.last();
    assert_eq!(upstream.path, "/v1beta/models/gemini-test:generateContent");
    assert_eq!(upstream.header("x-goog-api-key"), Some("sk-gemini-secret"));
    assert!(upstream.header("authorization").is_none());
    assert_eq!(
        upstream.body,
        json!({
            "systemInstruction": {"parts": [{"text": PROMPT}]},
            "contents": [{"role": "user", "parts": [{"text": "Good morning"}]}],
            "generationConfig": {"temperature": 0.25, "maxOutputTokens": 64},
        })
    );

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["id"], "resp_1");
    assert_eq!(body["model"], "gemini-test-001");
    assert_eq!(body["choices"][0]["message"], json!({"role": "assistant", "content": "Bonjour"}));
    assert_eq!(body["choices"][0]["finish_reason"], "stop");
    assert_eq!(body["usage"], json!({"prompt_tokens": 5, "completion_tokens": 2, "total_tokens": 7}));
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_gemini_stream_becomes_openai_chunks(pool: PgPool) {
    let mock = Mock::start(vec![Reply::sse(sse(&[
        json!({
            "candidates": [{"content": {"role": "model", "parts": [{"text": "Bon"}]}}],
            "modelVersion": "gemini-test-001",
            "responseId": "resp_2",
        }),
        json!({
            "candidates": [{"content": {"role": "model", "parts": [{"text": "jour"}]}, "finishReason": "STOP"}],
            "usageMetadata": {"promptTokenCount": 5, "candidatesTokenCount": 2, "totalTokenCount": 7},
        }),
    ]))])
    .await;
    let gateway = TestGateway::start(pool).await;
    let key = channel(&gateway, "gemini", &mock.url("/v1beta"), "gemini-test").await;

    let (status, _, events) = gateway.chat_stream(&key, request()).await;

    assert_eq!(mock.last().path, "/v1beta/models/gemini-test:streamGenerateContent?alt=sse");
    assert!(mock.last().body.get("stream").is_none(), "Gemini selects streaming by endpoint, not by a body field");

    assert_eq!(status, StatusCode::OK);
    let chunks = chunks(&events);
    assert!(chunks.iter().all(|chunk| chunk["id"] == "resp_2" && chunk["model"] == "gemini-test-001"));
    assert_eq!(chunks[0]["choices"][0]["delta"]["role"], "assistant");
    assert_eq!(stream_text(&events), "Bonjour");
    assert_eq!(chunks.last().unwrap()["choices"][0]["finish_reason"], "stop");
    assert_eq!(events.last().map(String::as_str), Some("[DONE]"));

    let log = gateway.last_log(1).await;
    assert_eq!(log["provider_kind"], "gemini");
    assert_eq!([&log["prompt_tokens"], &log["completion_tokens"]], [&json!(5), &json!(2)]);
}

// ---------------------------------------------------------------------------
// Across vendors
// ---------------------------------------------------------------------------

#[sqlx::test(migrations = "../../migrations")]
async fn failover_crosses_wire_formats(pool: PgPool) {
    let anthropic = Mock::start(vec![Reply::Status(
        529,
        json!({"type": "error", "error": {"type": "overloaded_error", "message": "Overloaded"}}),
    )])
    .await;
    let gemini = Mock::start(vec![Reply::Status(
        429,
        json!({"error": {"code": 429, "message": "Quota exceeded", "status": "RESOURCE_EXHAUSTED"}}),
    )])
    .await;
    let openrouter = Mock::text("Bonjour").await;
    let gateway = TestGateway::start(pool).await;

    let a = gateway.provider("claude", "anthropic", &anthropic.url("/v1")).await;
    let g = gateway.provider("gemini", "gemini", &gemini.url("/v1beta")).await;
    let o = gateway.provider("openrouter", "openrouter", &openrouter.url("/api/v1")).await;
    let (_, key) = gateway
        .channel(json!({
            "name": "multi",
            "system_prompt": PROMPT,
            "routes": [
                {"provider_id": a, "model": "claude-test"},
                {"provider_id": g, "model": "gemini-test"},
                {"provider_id": o, "model": "vendor/model"},
            ],
        }))
        .await;

    let (status, headers, body) = gateway.chat_json(&key, request()).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["x-aidigest-provider"], "openrouter");
    assert_eq!(headers["x-aidigest-model"], "vendor/model");
    assert_eq!(body["choices"][0]["message"]["content"], "Bonjour");

    // Each provider was asked in its own dialect, with the same prompt.
    assert_eq!(anthropic.last().body["system"], PROMPT);
    assert_eq!(gemini.last().body["systemInstruction"]["parts"][0]["text"], PROMPT);
    let forwarded = openrouter.last();
    assert_eq!(forwarded.path, "/api/v1/chat/completions");
    assert_eq!(forwarded.bearer(), Some("sk-openrouter-secret"));
    assert_eq!(forwarded.body["messages"][0], json!({"role": "system", "content": PROMPT}));
    assert_eq!(forwarded.body["model"], "vendor/model");

    let log = gateway.last_log(1).await;
    let attempts: Vec<(&str, i64, &str)> = log["attempts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| (a["kind"].as_str().unwrap(), a["status"].as_i64().unwrap(), a["outcome"].as_str().unwrap()))
        .collect();
    assert_eq!(attempts, [("anthropic", 529, "failover"), ("gemini", 429, "failover"), ("openrouter", 200, "success")]);
    assert!(log["attempts"][0]["error"].as_str().unwrap().contains("Overloaded"));
    assert!(log["attempts"][1]["error"].as_str().unwrap().contains("Quota exceeded"));
    assert_eq!(log["upstream_body"], forwarded.body, "the stored upstream body is the one that was answered");
}

#[sqlx::test(migrations = "../../migrations")]
async fn openai_compatible_vendors_keep_their_own_quirks(pool: PgPool) {
    let mock = Mock::start(vec![Reply::stream(&["ok"])]).await;
    let gateway = TestGateway::start(pool).await;

    let mut keys = Vec::new();
    for kind in ["openai", "openrouter", "omnirouter", "custom"] {
        keys.push((kind, channel(&gateway, kind, &mock.url("/v1"), "m").await));
    }
    let sent = |kind: &str| {
        let position = keys.iter().position(|(name, _)| *name == kind).unwrap();
        mock.seen()[position].body.clone()
    };
    for (_, key) in &keys {
        let (status, _, events) = gateway.chat_stream(key, request()).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(stream_text(&events), "ok");
    }

    // OpenAI's current models reject the deprecated `max_tokens`.
    assert_eq!(sent("openai")["max_completion_tokens"], 64);
    assert!(sent("openai").get("max_tokens").is_none());
    // The compatible servers often know only the old name.
    for kind in ["openrouter", "omnirouter", "custom"] {
        assert_eq!(sent(kind)["max_tokens"], 64, "{kind}");
        assert!(sent(kind).get("max_completion_tokens").is_none(), "{kind}");
    }
    // Usage is requested wherever the parameter is known to be understood.
    for kind in ["openai", "openrouter", "omnirouter"] {
        assert_eq!(sent(kind)["stream_options"]["include_usage"], true, "{kind}");
    }
    assert!(sent("custom").get("stream_options").is_none(), "an unknown server is sent nothing it did not ask for");

    let logs = gateway.logs(4).await;
    assert_eq!(logs[0]["total_tokens"], 12);
    assert_eq!(logs[3]["total_tokens"], Value::Null, "no usage chunk, no token counts");
    assert_eq!(logs[3]["status_code"], 200);
}
