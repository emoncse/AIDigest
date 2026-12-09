//! The `/v1` surface: authentication, prompt injection, and what gets logged.

use http::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::common::{Mock, Reply, TestGateway, user};

#[sqlx::test(migrations = "../../migrations")]
async fn a_channel_key_is_required_and_either_header_carries_it(pool: PgPool) {
    let mock = Mock::text("hello").await;
    let gateway = TestGateway::start(pool).await;
    let key = gateway.simple_channel(&mock).await;
    let url = gateway.url("/v1/chat/completions");

    let missing = gateway.http.post(&url).json(&user("hi")).send().await.unwrap();
    assert_eq!(missing.status(), StatusCode::UNAUTHORIZED);
    assert!(missing.headers().contains_key("x-request-id"));
    let body: Value = missing.json().await.unwrap();
    assert_eq!(body["error"]["code"], "missing_api_key");
    assert_eq!(body["error"]["type"], "authentication_error");

    let (status, _, body) = gateway.chat_json("aid_this-key-does-not-exist", user("hi")).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"]["code"], "invalid_api_key");
    assert_eq!(mock.hits(), 0, "nothing reaches a provider without a valid key");

    let (status, _, body) = gateway.chat_json(&key, user("hi")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["choices"][0]["message"]["content"], "hello");

    // OpenAI SDKs can only send `Authorization: Bearer`.
    let bearer = gateway.http.post(&url).bearer_auth(&key).json(&user("hi")).send().await.unwrap();
    assert_eq!(bearer.status(), StatusCode::OK);
    assert_eq!(mock.hits(), 2);

    let live = gateway.admin_get("/stats/overview?window=1h").await;
    assert_eq!(live["live"]["auth_failures"], 2);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_disabled_channel_refuses_requests(pool: PgPool) {
    let mock = Mock::text("hello").await;
    let gateway = TestGateway::start(pool).await;
    let provider = gateway.provider("primary", "openai", &mock.url("/v1")).await;
    let routes = json!([{"provider_id": provider, "model": "m"}]);
    let (id, key) = gateway.channel(json!({"name": "c", "routes": routes})).await;

    let (status, _) =
        gateway.admin_put(&format!("/channels/{id}"), json!({"name": "c", "enabled": false, "routes": routes})).await;
    assert_eq!(status, StatusCode::OK);

    let (status, headers, body) = gateway.chat_json(&key, user("hi")).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["error"]["code"], "channel_disabled");
    assert_eq!(mock.hits(), 0);

    // The refusal is on the channel's record, so whoever switched the channel
    // off can see what is still calling it. The body was never read.
    let log = gateway.last_log(1).await;
    assert_eq!(log["id"], headers["x-request-id"].to_str().unwrap());
    assert_eq!(log["channel_id"], id);
    assert_eq!(log["status_code"], 403);
    assert_eq!(log["error_kind"], "channel_disabled");
    assert_eq!(log["attempt_count"], 0);
    assert!(log["request_body"].is_null() && log["upstream_body"].is_null());
    assert!(log["provider_name"].is_null());

    // A key no channel has cannot be filed under one: it is counted, not
    // recorded. The refusal after it is recorded, and records are written in
    // order, so a record of the unknown key would be there by then.
    let (status, _, _) = gateway.chat_json("aid_this-key-does-not-exist", user("hi")).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    gateway.chat_json(&key, user("again")).await;
    let logs = gateway.logs(2).await;
    assert_eq!(logs.len(), 2);
    assert!(logs.iter().all(|log| log["status_code"] == 403));
    let live = gateway.admin_get("/stats/overview?window=1h").await;
    assert_eq!(live["live"]["auth_failures"], 3);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_completion_is_translated_dispatched_and_fully_audited(pool: PgPool) {
    let mock = Mock::text("The answer is 42.").await;
    let gateway = TestGateway::start(pool).await;
    let provider = gateway.provider("primary", "openai", &mock.url("/v1")).await;
    let (channel_id, key) = gateway
        .channel(json!({
            "name": "support",
            "system_prompt": "Answer in one sentence.",
            "injection_mode": "prepend",
            "routes": [{"provider_id": provider, "model": "mock-model"}],
        }))
        .await;

    let request = json!({
        "model": "client-model",
        "messages": [{"role": "user", "content": "What is six times seven?"}],
        "temperature": 0.2,
        "vendor_extension": {"kept": true},
    });
    let (status, headers, body) = gateway.chat_json(&key, request.clone()).await;

    // What the client gets: an OpenAI completion and routing headers.
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["object"], "chat.completion");
    assert_eq!(body["choices"][0]["message"]["content"], "The answer is 42.");
    assert_eq!(body["usage"]["total_tokens"], 18);
    assert_eq!(headers["x-aidigest-provider"], "primary");
    assert_eq!(headers["x-aidigest-model"], "mock-model");
    assert_eq!(headers["x-aidigest-attempts"], "1");
    let request_id = headers["x-request-id"].to_str().unwrap().to_owned();

    // What the provider got: the vendor key from the vault, the route's
    // model, the injected prompt, and fields the gateway does not model.
    let upstream = mock.last();
    assert_eq!(upstream.path, "/v1/chat/completions");
    assert_eq!(upstream.bearer(), Some("sk-primary-secret"));
    assert!(upstream.header("x-api-key").is_none(), "the channel key never travels upstream");
    assert_eq!(upstream.body["model"], "mock-model");
    assert_eq!(upstream.body["messages"][0], json!({"role": "system", "content": "Answer in one sentence."}));
    assert_eq!(upstream.body["messages"][1]["content"], "What is six times seven?");
    assert_eq!(upstream.body["temperature"], 0.2);
    assert_eq!(upstream.body["vendor_extension"], json!({"kept": true}));

    // What was recorded, after the response.
    let log = gateway.last_log(1).await;
    assert_eq!(log["id"], request_id.as_str(), "the audit row is keyed by the id the client received");
    assert_eq!(log["source"], "api");
    assert_eq!(log["channel_id"], channel_id.as_str());
    assert_eq!(log["channel_name"], "support");
    assert_eq!(log["routing_mode"], "sequential");
    assert_eq!(log["provider_id"], provider.as_str());
    assert_eq!(log["provider_name"], "primary");
    assert_eq!(log["provider_kind"], "openai");
    assert_eq!(log["model_requested"], "client-model");
    assert_eq!(log["model_used"], "mock-model");
    assert_eq!(log["stream"], false);
    assert_eq!(log["status_code"], 200);
    assert_eq!(log["error_kind"], Value::Null);
    assert_eq!(log["finish_reason"], "stop");
    assert_eq!(log["injection_mode"], "prepend");
    assert_eq!(log["injected_prompt"], "Answer in one sentence.");
    assert_eq!(log["request_preview"], "What is six times seven?");
    assert_eq!(log["response_preview"], "The answer is 42.");
    assert_eq!(log["request_body"], request, "the request is stored as the client sent it");
    assert_eq!(log["upstream_body"], upstream.body, "and as it was dispatched");
    assert_eq!(log["response_body"], body, "and the response as it was returned");
    assert_eq!(
        [&log["prompt_tokens"], &log["completion_tokens"], &log["total_tokens"]],
        [&json!(11), &json!(7), &json!(18)]
    );
    assert_eq!(log["ttft_ms"], Value::Null, "time to first token is a streaming measurement");
    assert!(log["latency_ms"].as_i64().unwrap() >= 0);
    assert_eq!(log["client_ip"], "127.0.0.1");
    assert_eq!(log["attempt_count"], 1);
    assert_eq!(log["attempts"][0]["outcome"], "success");
    assert_eq!(log["attempts"][0]["status"], 200);
    assert_eq!(log["attempts"][0]["provider"], "primary");
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_system_prompt_is_injected_according_to_the_channel_mode(pool: PgPool) {
    let mock = Mock::text("ok").await;
    let gateway = TestGateway::start(pool).await;
    let provider = gateway.provider("primary", "openai", &mock.url("/v1")).await;

    let mut keys = std::collections::HashMap::new();
    for mode in ["prepend", "override", "append"] {
        let (_, key) = gateway
            .channel(json!({
                "name": mode,
                "system_prompt": "CHANNEL",
                "injection_mode": mode,
                "routes": [{"provider_id": provider, "model": "m"}],
            }))
            .await;
        keys.insert(mode, key);
    }
    let with_system = json!({"messages": [
        {"role": "system", "content": "CLIENT"},
        {"role": "user", "content": "hi"},
    ]});
    let system_messages = |body: &Value| -> Vec<String> {
        body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|message| message["role"] == "system")
            .map(|message| message["content"].as_str().unwrap().to_owned())
            .collect()
    };

    gateway.chat(&keys["prepend"], with_system.clone()).await;
    assert_eq!(system_messages(&mock.last().body), ["CHANNEL\n\nCLIENT"]);

    gateway.chat(&keys["append"], with_system.clone()).await;
    assert_eq!(system_messages(&mock.last().body), ["CLIENT\n\nCHANNEL"]);

    gateway.chat(&keys["override"], with_system.clone()).await;
    assert_eq!(system_messages(&mock.last().body), ["CHANNEL"], "the client's own instructions are replaced");

    // With no system message from the client, every mode adds exactly one.
    for mode in ["prepend", "override", "append"] {
        gateway.chat(&keys[mode], user("hi")).await;
        let body = mock.last().body;
        assert_eq!(system_messages(&body), ["CHANNEL"], "{mode}");
        assert_eq!(body["messages"][0]["role"], "system", "{mode}: the system message leads");
        assert_eq!(body["messages"].as_array().unwrap().len(), 2, "{mode}");
    }

    let logs = gateway.logs(6).await;
    assert_eq!(logs[2]["injection_mode"], "override");
    assert_eq!(logs[2]["injected_prompt"], "CHANNEL");
    assert_eq!(logs[2]["request_body"], with_system, "the stored request is the client's, before injection");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_channel_without_a_prompt_forwards_the_conversation_untouched(pool: PgPool) {
    let mock = Mock::text("ok").await;
    let gateway = TestGateway::start(pool).await;
    let key = gateway.simple_channel(&mock).await;

    gateway.chat(&key, user("hi")).await;
    assert_eq!(mock.last().body["messages"], json!([{"role": "user", "content": "hi"}]));
    let log = gateway.last_log(1).await;
    assert_eq!(log["injection_mode"], Value::Null);
    assert_eq!(log["injected_prompt"], Value::Null);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_request_the_provider_rejects_is_relayed_not_retried(pool: PgPool) {
    let strict = Mock::start(vec![Reply::error(400, "temperature must be at most 2")]).await;
    let spare = Mock::text("never used").await;
    let gateway = TestGateway::start(pool).await;
    let first = gateway.provider("strict", "openai", &strict.url("/v1")).await;
    let second = gateway.provider("spare", "openai", &spare.url("/v1")).await;
    let (_, key) = gateway
        .channel(json!({"name": "c", "routes": [
            {"provider_id": first, "model": "m"},
            {"provider_id": second, "model": "m"},
        ]}))
        .await;

    let (status, headers, body) = gateway.chat_json(&key, user("hi")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["message"], "temperature must be at most 2");
    assert_eq!(body["error"]["code"], "mock_code", "the provider's own error code is passed on");
    assert_eq!(headers["x-aidigest-provider"], "strict");
    assert_eq!(spare.hits(), 0, "a malformed request is not shopped around");

    let log = gateway.last_log(1).await;
    assert_eq!(log["status_code"], 400);
    assert_eq!(log["error_kind"], "upstream_rejected");
    assert_eq!(log["attempts"][0]["outcome"], "rejected");
    assert_eq!(log["response_body"], body);
}

#[sqlx::test(migrations = "../../migrations")]
async fn malformed_requests_are_refused_and_still_audited(pool: PgPool) {
    let mock = Mock::text("ok").await;
    let gateway = TestGateway::start(pool).await;
    let key = gateway.simple_channel(&mock).await;
    let post = |body: &'static str| {
        gateway
            .http
            .post(gateway.url("/v1/chat/completions"))
            .header("x-api-key", &key)
            .header("content-type", "application/json")
            .body(body)
            .send()
    };

    let not_json = post("{\"messages\": [").await.unwrap();
    assert_eq!(not_json.status(), StatusCode::BAD_REQUEST);
    let body: Value = not_json.json().await.unwrap();
    assert_eq!(body["error"]["code"], "invalid_request");
    assert_eq!(body["error"]["type"], "invalid_request_error");

    let no_messages = post("{\"model\": \"m\", \"messages\": []}").await.unwrap();
    assert_eq!(no_messages.status(), StatusCode::BAD_REQUEST);

    let wrong_shape = post("{\"model\": \"m\", \"messages\": \"hello\"}").await.unwrap();
    assert_eq!(wrong_shape.status(), StatusCode::BAD_REQUEST);
    assert_eq!(mock.hits(), 0);

    let logs = gateway.logs(3).await;
    assert!(logs.iter().all(|log| log["status_code"] == 400 && log["error_kind"] == "invalid_request"));
    assert_eq!(logs[0]["request_body"]["_invalid_json"], true, "unparseable bodies are kept as text");
    assert_eq!(logs[0]["request_body"]["_raw"], "{\"messages\": [");
    assert_eq!(logs[0]["provider_name"], Value::Null);
    assert_eq!(logs[0]["attempt_count"], 0);
}

#[sqlx::test(migrations = "../../migrations")]
async fn oversized_requests_are_refused(pool: PgPool) {
    let mock = Mock::text("ok").await;
    let gateway = TestGateway::start_with(pool, &[("MAX_REQUEST_BODY_BYTES", "2048")]).await;
    let key = gateway.simple_channel(&mock).await;

    let (status, _, body) = gateway.chat_json(&key, user(&"x".repeat(10_000))).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(body["error"]["code"], "payload_too_large");
    assert_eq!(mock.hits(), 0);
    assert_eq!(gateway.last_log(1).await["status_code"], 413);
}

#[sqlx::test(migrations = "../../migrations")]
async fn requests_that_cannot_be_routed_say_why(pool: PgPool) {
    let mock = Mock::text("ok").await;
    let gateway = TestGateway::start(pool).await;
    let provider = gateway.provider("primary", "openai", &mock.url("/v1")).await;

    let (_, empty) = gateway.channel(json!({"name": "no-routes"})).await;
    let (status, _, body) = gateway.chat_json(&empty, user("hi")).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["error"]["code"], "no_routes");

    // A route with no model forwards the client's — which must then exist.
    let (_, passthrough) = gateway.channel(json!({"name": "passthrough", "routes": [{"provider_id": provider}]})).await;
    let (status, headers, body) =
        gateway.chat_json(&passthrough, json!({"messages": [{"role": "user", "content": "hi"}]})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], "model_required");
    assert_eq!(mock.hits(), 0);
    // The route is on record as passed over, but nothing was tried.
    assert!(headers.get("x-aidigest-attempts").is_none());
    let log = gateway.last_log(2).await;
    assert_eq!(log["attempt_count"], 0);
    assert_eq!(log["attempts"][0]["outcome"], "skipped");

    let (status, _, _) = gateway.chat_json(&passthrough, user("hi")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(mock.last().body["model"], "client-model", "the client's model is forwarded");
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_model_list_shows_what_the_channel_routes_to(pool: PgPool) {
    let mock = Mock::text("ok").await;
    let gateway = TestGateway::start(pool).await;
    let provider = gateway.provider("primary", "openai", &mock.url("/v1")).await;
    let (_, key) = gateway
        .channel(json!({"name": "c", "routes": [
            {"provider_id": provider, "model": "fast"},
            {"provider_id": provider, "model": "smart"},
            {"provider_id": provider, "model": ""},
        ]}))
        .await;

    let response = gateway.http.get(gateway.url("/v1/models")).header("x-api-key", &key).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body: Value = response.json().await.unwrap();
    let ids: Vec<&str> = body["data"].as_array().unwrap().iter().map(|model| model["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["fast", "smart"]);

    let anonymous = gateway.http.get(gateway.url("/v1/models")).send().await.unwrap();
    assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrations = "../../migrations")]
async fn routing_headers_can_be_withheld_from_clients(pool: PgPool) {
    let failing = Mock::start(vec![Reply::error(500, "boom")]).await;
    let gateway = TestGateway::start_with(pool, &[("EXPOSE_ROUTING_HEADERS", "false")]).await;
    let provider = gateway.provider("secret-vendor", "openai", &failing.url("/v1")).await;
    let (_, key) = gateway.channel(json!({"name": "c", "routes": [{"provider_id": provider, "model": "m"}]})).await;

    let (status, headers, body) = gateway.chat_json(&key, user("hi")).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert!(headers.contains_key("x-request-id"));
    assert!(!headers.contains_key("x-aidigest-provider"));
    assert!(!body.to_string().contains("secret-vendor"), "{body}");
}
