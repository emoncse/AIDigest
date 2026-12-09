//! Streamed completions: pass-through, failover before the first chunk, and
//! every way a stream can end badly once the client has started reading.

use std::time::{Duration, Instant};

use http::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::common::{Mock, Reply, TestGateway, stream_text, user};

fn chunks(events: &[String]) -> Vec<Value> {
    events.iter().filter_map(|data| serde_json::from_str(data).ok()).collect()
}

/// The in-band error a failed stream ends with, if it ends with one.
fn stream_error(events: &[String]) -> Option<Value> {
    let last: Value = serde_json::from_str(events.last()?).ok()?;
    last.get("error").cloned()
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_stream_is_passed_through_and_audited_once_it_ends(pool: PgPool) {
    let mock = Mock::start(vec![Reply::stream(&["Hel", "lo", " world"])]).await;
    let gateway = TestGateway::start(pool).await;
    let key = gateway.simple_channel(&mock).await;

    let (status, headers, events) = gateway.chat_stream(&key, user("hi")).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["content-type"], "text/event-stream");
    assert_eq!(headers["cache-control"], "no-cache");
    assert_eq!(headers["x-aidigest-provider"], "primary");
    assert_eq!(events.last().map(String::as_str), Some("[DONE]"), "the stream ends with the sentinel");

    let chunks = chunks(&events);
    assert_eq!(chunks.len(), events.len() - 1, "everything before the sentinel is a chunk");
    assert!(chunks.iter().all(|chunk| chunk["object"] == "chat.completion.chunk" && chunk["id"] == "chatcmpl-mock"));
    assert_eq!(chunks[0]["choices"][0]["delta"]["role"], "assistant");
    assert_eq!(stream_text(&events), "Hello world");
    assert_eq!(chunks.last().unwrap()["choices"][0]["finish_reason"], "stop");
    assert!(
        chunks.iter().all(|chunk| chunk.get("usage").is_none_or(Value::is_null)),
        "a client that did not ask for usage is not sent the usage chunk"
    );

    // The gateway asks the provider for usage regardless, for its own records.
    let upstream = mock.last();
    assert_eq!(upstream.body["stream"], true);
    assert_eq!(upstream.body["stream_options"]["include_usage"], true);
    assert_eq!(upstream.header("accept"), Some("text/event-stream"));

    let log = gateway.last_log(1).await;
    assert_eq!(log["stream"], true);
    assert_eq!(log["status_code"], 200);
    assert_eq!(log["finish_reason"], "stop");
    assert_eq!(log["response_preview"], "Hello world");
    assert_eq!(log["response_body"]["object"], "chat.completion", "the stream is stored reassembled");
    assert_eq!(log["response_body"]["choices"][0]["message"], json!({"role": "assistant", "content": "Hello world"}));
    assert_eq!(
        [&log["prompt_tokens"], &log["completion_tokens"], &log["total_tokens"]],
        [&json!(11), &json!(3), &json!(14)]
    );
    let (ttft, latency) = (log["ttft_ms"].as_i64().unwrap(), log["latency_ms"].as_i64().unwrap());
    assert!(ttft >= 0 && ttft <= latency, "ttft {ttft} ms, total {latency} ms");
}

#[sqlx::test(migrations = "../../migrations")]
async fn usage_is_forwarded_to_clients_that_ask_for_it(pool: PgPool) {
    let mock = Mock::start(vec![Reply::stream(&["a", "b"])]).await;
    let gateway = TestGateway::start(pool).await;
    let key = gateway.simple_channel(&mock).await;

    let mut request = user("hi");
    request["stream_options"] = json!({"include_usage": true});
    let (_, _, events) = gateway.chat_stream(&key, request).await;

    let chunks = chunks(&events);
    let usage = chunks.last().unwrap();
    assert_eq!(usage["choices"], json!([]), "usage travels in a trailing chunk without choices");
    assert_eq!(usage["usage"], json!({"prompt_tokens": 11, "completion_tokens": 2, "total_tokens": 13}));
    assert_eq!(usage["id"], "chatcmpl-mock");
    assert_eq!(chunks[chunks.len() - 2]["choices"][0]["finish_reason"], "stop");
    assert_eq!(events.last().map(String::as_str), Some("[DONE]"));
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_stream_that_fails_before_its_first_chunk_fails_over(pool: PgPool) {
    // Three ways a stream can turn out to be useless before it has said
    // anything: an error status, an error in-band, and an empty stream.
    let refusing = Mock::start(vec![Reply::error(503, "overloaded")]).await;
    let in_band = Mock::start(vec![Reply::sse(
        "data: {\"error\":{\"message\":\"upstream model crashed\",\"type\":\"server_error\"}}\n\n",
    )])
    .await;
    let empty = Mock::start(vec![Reply::sse("data: [DONE]\n\n")]).await;
    let healthy = Mock::start(vec![Reply::stream(&["fine"])]).await;
    let gateway = TestGateway::start(pool).await;

    let mut routes = Vec::new();
    for (name, mock) in [("refusing", &refusing), ("in-band", &in_band), ("empty", &empty), ("healthy", &healthy)] {
        let provider = gateway.provider(name, "openai", &mock.url("/v1")).await;
        routes.push(json!({"provider_id": provider, "model": "m"}));
    }
    let (_, key) = gateway.channel(json!({"name": "c", "routes": routes})).await;

    let (status, headers, events) = gateway.chat_stream(&key, user("hi")).await;

    // The client sees one clean stream and no trace of the three failures.
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["x-aidigest-provider"], "healthy");
    assert_eq!(headers["x-aidigest-attempts"], "4");
    assert_eq!(stream_text(&events), "fine");
    assert_eq!(events.last().map(String::as_str), Some("[DONE]"));
    assert!(stream_error(&events).is_none());

    let log = gateway.last_log(1).await;
    assert_eq!(log["status_code"], 200);
    let attempts = log["attempts"].as_array().unwrap();
    let outcomes: Vec<&str> = attempts.iter().map(|attempt| attempt["outcome"].as_str().unwrap()).collect();
    assert_eq!(outcomes, ["failover", "failover", "failover", "success"]);
    assert_eq!(attempts[0]["status"], 503);
    assert!(attempts[1]["error"].as_str().unwrap().contains("upstream model crashed"));
    assert!(attempts[2]["error"].as_str().unwrap().contains("without sending anything"));
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_stream_cut_short_ends_with_an_error_and_never_with_done(pool: PgPool) {
    let mock = Mock::start(vec![Reply::Unfinished(vec!["par", "tial"])]).await;
    let spare = Mock::text("never used").await;
    let gateway = TestGateway::start(pool).await;
    let first = gateway.provider("primary", "openai", &mock.url("/v1")).await;
    let second = gateway.provider("spare", "openai", &spare.url("/v1")).await;
    let (_, key) = gateway
        .channel(json!({"name": "c", "routes": [
            {"provider_id": first, "model": "m"},
            {"provider_id": second, "model": "m"},
        ]}))
        .await;

    let (status, _, events) = gateway.chat_stream(&key, user("hi")).await;

    assert_eq!(status, StatusCode::OK, "the status line had already been sent");
    assert_eq!(stream_text(&events), "partial", "what arrived is still delivered");
    let error = stream_error(&events).expect("the stream ends with an error event");
    assert_eq!(error["code"], "stream_truncated");
    assert_eq!(error["type"], "upstream_error");
    assert!(!events.iter().any(|event| event == "[DONE]"), "a partial answer must not look complete");
    assert_eq!(spare.hits(), 0, "output already sent cannot be taken back, so there is no failover");

    let log = gateway.last_log(1).await;
    assert_eq!(log["status_code"], 502);
    assert_eq!(log["error_kind"], "stream_truncated");
    assert_eq!(log["response_preview"], "partial", "the audit row keeps what the client saw");
    assert_eq!(log["provider_name"], "primary");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_dropped_upstream_connection_is_reported_in_band(pool: PgPool) {
    let mock = Mock::start(vec![Reply::Broken(vec!["par"])]).await;
    let gateway = TestGateway::start(pool).await;
    let key = gateway.simple_channel(&mock).await;

    let (status, _, events) = gateway.chat_stream(&key, user("hi")).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(stream_text(&events), "par");
    let error = stream_error(&events).expect("the stream ends with an error event");
    assert_eq!(error["code"], "upstream_stream_error");
    assert_eq!(error["message"], "the connection to the provider failed", "no transport detail reaches the client");
    assert!(!events.iter().any(|event| event == "[DONE]"));

    let log = gateway.last_log(1).await;
    assert_eq!(log["status_code"], 502);
    assert_eq!(log["error_kind"], "upstream_stream_error");
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_error_the_provider_reports_mid_stream_is_passed_on(pool: PgPool) {
    let body = concat!(
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",",
        "\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"So\"},\"finish_reason\":null}]}\n\n",
        "data: {\"error\":{\"message\":\"The server had an error while generating\",\"type\":\"server_error\"}}\n\n",
        "data: [DONE]\n\n",
    );
    let mock = Mock::start(vec![Reply::sse(body)]).await;
    let gateway = TestGateway::start(pool).await;
    let key = gateway.simple_channel(&mock).await;

    let (_, _, events) = gateway.chat_stream(&key, user("hi")).await;

    assert_eq!(stream_text(&events), "So");
    let error = stream_error(&events).expect("the stream ends with an error event");
    assert_eq!(error["code"], "upstream_stream_error");
    assert_eq!(error["message"], "The server had an error while generating");
    assert!(
        !events.iter().any(|event| event == "[DONE]"),
        "the provider's own sentinel is not forwarded after an error"
    );
    assert_eq!(gateway.last_log(1).await["status_code"], 502);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_stream_that_goes_silent_is_ended_after_the_channel_timeout(pool: PgPool) {
    let mock = Mock::start(vec![Reply::Stall(vec!["wait"])]).await;
    let gateway = TestGateway::start(pool).await;
    let provider = gateway.provider("primary", "openai", &mock.url("/v1")).await;
    let (_, key) = gateway
        .channel(json!({"name": "c", "timeout_ms": 1000, "routes": [{"provider_id": provider, "model": "m"}]}))
        .await;

    let started = Instant::now();
    let (_, _, events) = gateway.chat_stream(&key, user("hi")).await;
    let elapsed = started.elapsed();

    assert!(elapsed >= Duration::from_millis(1000) && elapsed < Duration::from_millis(4000), "{elapsed:?}");
    assert_eq!(stream_text(&events), "wait");
    let error = stream_error(&events).expect("the stream ends with an error event");
    assert_eq!(error["code"], "upstream_idle_timeout");

    let log = gateway.last_log(1).await;
    assert_eq!(log["status_code"], 504);
    assert_eq!(log["error_kind"], "upstream_idle_timeout");
    // The gateway hung up on the provider, not the other way round.
    let deadline = Instant::now() + Duration::from_secs(5);
    while !mock.was_abandoned() {
        assert!(Instant::now() < deadline, "the stalled upstream request was never released");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_client_that_hangs_up_is_recorded_and_the_provider_request_is_cancelled(pool: PgPool) {
    let tokens = vec!["one ", "two ", "three ", "four ", "five ", "six ", "seven ", "eight "];
    let mock = Mock::start(vec![Reply::Stream(tokens, Duration::from_millis(150))]).await;
    let gateway = TestGateway::start(pool).await;
    let key = gateway.simple_channel(&mock).await;

    let mut request = user("hi");
    request["stream"] = json!(true);
    let mut response = gateway.chat(&key, request).await;
    assert_eq!(response.status(), StatusCode::OK);
    let first = response.chunk().await.unwrap().expect("the first frame");
    assert!(first.starts_with(b"data: "));
    drop(response); // The client walks away mid-answer.

    // The audit row appears without the stream ever having finished...
    let log = gateway.last_log(1).await;
    assert_eq!(log["status_code"], 499);
    assert_eq!(log["error_kind"], "client_closed");
    assert_eq!(log["stream"], true);
    assert_eq!(log["provider_name"], "primary");
    assert!(
        log["latency_ms"].as_i64().unwrap() < 1200,
        "recorded when the client left, not when the stream would have ended"
    );

    // ...the provider is not left generating tokens nobody will read...
    let deadline = Instant::now() + Duration::from_secs(5);
    while !mock.was_abandoned() {
        assert!(Instant::now() < deadline, "the upstream request was never cancelled");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // ...and a disconnect is not counted as an error.
    let overview = gateway.admin_get("/stats/overview?window=1h").await;
    assert_eq!(overview["totals"]["requests"], 1);
    assert_eq!(overview["totals"]["cancelled"], 1);
    assert_eq!(overview["totals"]["errors"], 0);
    assert_eq!(overview["live"]["in_flight"], 0);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_quiet_stream_is_kept_alive_with_comments(pool: PgPool) {
    let mock = Mock::start(vec![Reply::Gap(vec!["thinking"], Duration::from_millis(1500))]).await;
    let gateway = TestGateway::start_with(pool, &[("SSE_KEEP_ALIVE_SECS", "1")]).await;
    let key = gateway.simple_channel(&mock).await;

    let mut request = user("hi");
    request["stream"] = json!(true);
    let body = gateway.chat(&key, request).await.text().await.unwrap();

    assert_eq!(body.matches(": keep-alive\n\n").count(), 1, "{body}");
    let (before, after) = body.split_once(": keep-alive\n\n").unwrap();
    assert!(before.contains("thinking"), "the comment fills the silence after the last token");
    assert!(after.ends_with("data: [DONE]\n\n"), "and the stream then completes normally");
    assert_eq!(gateway.last_log(1).await["status_code"], 200);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_provider_that_answers_a_stream_request_in_one_piece_is_replayed_as_a_stream(pool: PgPool) {
    let mock = Mock::text("whole answer").await;
    let gateway = TestGateway::start(pool).await;
    let key = gateway.simple_channel(&mock).await;

    let mut request = user("hi");
    request["stream_options"] = json!({"include_usage": true});
    let (status, headers, events) = gateway.chat_stream(&key, request).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["content-type"], "text/event-stream");
    let chunks = chunks(&events);
    assert_eq!(chunks[0]["choices"][0]["delta"], json!({"role": "assistant", "content": "whole answer"}));
    assert_eq!(chunks[1]["choices"][0]["finish_reason"], "stop");
    assert_eq!(chunks[2]["usage"]["total_tokens"], 18);
    assert_eq!(events.last().map(String::as_str), Some("[DONE]"));

    let log = gateway.last_log(1).await;
    assert_eq!(log["stream"], true);
    assert_eq!(log["response_preview"], "whole answer");
    assert_eq!(log["total_tokens"], 18);
}

#[sqlx::test(migrations = "../../migrations")]
async fn many_streams_at_once_stay_separate(pool: PgPool) {
    let mock = Mock::start(vec![Reply::Stream(vec!["a", "b", "c", "d"], Duration::from_millis(5))]).await;
    let gateway = TestGateway::start(pool).await;
    let key = gateway.simple_channel(&mock).await;

    let streams = (0..40).map(|_| gateway.chat_stream(&key, user("hi")));
    for (status, _, events) in futures_util::future::join_all(streams).await {
        assert_eq!(status, StatusCode::OK);
        assert_eq!(stream_text(&events), "abcd");
        assert_eq!(events.last().map(String::as_str), Some("[DONE]"));
    }

    let logs = gateway.logs(40).await;
    assert_eq!(logs.len(), 40);
    assert!(logs.iter().all(|log| log["status_code"] == 200 && log["response_preview"] == "abcd"));
    let ids: std::collections::HashSet<&str> = logs.iter().map(|log| log["id"].as_str().unwrap()).collect();
    assert_eq!(ids.len(), 40);
}
