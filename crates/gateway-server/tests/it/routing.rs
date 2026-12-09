//! Routing modes, failover, the circuit breaker, and configuration sync.

use std::time::{Duration, Instant};

use http::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::common::{Mock, Reply, TestGateway, user};

/// Registers one provider per mock and a channel that routes to all of them
/// in the given mode. `weights` may be empty.
async fn channel(gateway: &TestGateway, mode: &str, mocks: &[(&str, &Mock)], weights: &[u32], extra: Value) -> String {
    let mut routes = Vec::new();
    for (position, (name, mock)) in mocks.iter().enumerate() {
        let provider = gateway.provider(name, "openai", &mock.url("/v1")).await;
        routes.push(json!({
            "provider_id": provider,
            "model": "m",
            "weight": weights.get(position).copied().unwrap_or(0),
        }));
    }
    let mut body = json!({"name": "routed", "routing_mode": mode, "routes": routes});
    if let (Some(body), Some(extra)) = (body.as_object_mut(), extra.as_object()) {
        body.extend(extra.clone());
    }
    gateway.channel(body).await.1
}

#[sqlx::test(migrations = "../../migrations")]
async fn sequential_routing_fails_over_in_strict_priority_order(pool: PgPool) {
    let limited = Mock::start(vec![Reply::error(429, "slow down")]).await;
    let broken = Mock::start(vec![Reply::error(500, "internal error")]).await;
    let healthy = Mock::text("from the third").await;
    let gateway = TestGateway::start(pool).await;
    let key =
        channel(&gateway, "sequential", &[("a", &limited), ("b", &broken), ("c", &healthy)], &[], json!({})).await;

    for round in 1..=2 {
        let (status, headers, body) = gateway.chat_json(&key, user("hi")).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["choices"][0]["message"]["content"], "from the third");
        assert_eq!(headers["x-aidigest-provider"], "c");
        assert_eq!(headers["x-aidigest-attempts"], "3");
        // Strict order: every request starts again from the top.
        assert_eq!([limited.hits(), broken.hits(), healthy.hits()], [round, round, round]);
    }

    let log = gateway.last_log(2).await;
    assert_eq!(log["status_code"], 200);
    assert_eq!(log["provider_name"], "c");
    assert_eq!(log["attempt_count"], 3);
    let attempts = log["attempts"].as_array().unwrap();
    let summary: Vec<(&str, i64, &str)> = attempts
        .iter()
        .map(|a| (a["provider"].as_str().unwrap(), a["status"].as_i64().unwrap(), a["outcome"].as_str().unwrap()))
        .collect();
    assert_eq!(summary, [("a", 429, "failover"), ("b", 500, "failover"), ("c", 200, "success")]);
    assert!(attempts[0]["error"].as_str().unwrap().contains("slow down"));
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_provider_that_does_not_answer_in_time_is_failed_over(pool: PgPool) {
    let silent = Mock::start(vec![Reply::Hang]).await;
    let healthy = Mock::text("rescued").await;
    let gateway = TestGateway::start(pool).await;
    let key =
        channel(&gateway, "sequential", &[("silent", &silent), ("b", &healthy)], &[], json!({"timeout_ms": 1000}))
            .await;

    let started = Instant::now();
    let (status, _, body) = gateway.chat_json(&key, user("hi")).await;
    let elapsed = started.elapsed();

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["choices"][0]["message"]["content"], "rescued");
    assert!(elapsed >= Duration::from_millis(1000), "waited the channel's timeout: {elapsed:?}");
    assert!(elapsed < Duration::from_millis(4000), "and not much longer: {elapsed:?}");

    let log = gateway.last_log(1).await;
    assert_eq!(log["attempts"][0]["status"], Value::Null, "no response was ever received");
    assert!(log["attempts"][0]["error"].as_str().unwrap().contains("timed out after 1000 ms"));
    assert_eq!(log["attempts"][1]["outcome"], "success");
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_unreachable_provider_is_failed_over(pool: PgPool) {
    let healthy = Mock::text("rescued").await;
    let gateway = TestGateway::start(pool).await;
    // A port nothing listens on.
    let closed = {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        format!("http://{}/v1", listener.local_addr().unwrap())
    };
    let dead = gateway.provider("dead", "custom", &closed).await;
    let live = gateway.provider("live", "openai", &healthy.url("/v1")).await;
    let (_, key) = gateway
        .channel(json!({"name": "c", "routes": [
            {"provider_id": dead, "model": "m"},
            {"provider_id": live, "model": "m"},
        ]}))
        .await;

    let (status, headers, _) = gateway.chat_json(&key, user("hi")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["x-aidigest-provider"], "live");
    assert_eq!(gateway.last_log(1).await["attempts"][0]["outcome"], "failover");
}

#[sqlx::test(migrations = "../../migrations")]
async fn when_every_provider_fails_the_status_says_what_kind_of_failure(pool: PgPool) {
    let limited_a = Mock::start(vec![Reply::error(429, "quota")]).await;
    let limited_b = Mock::start(vec![Reply::error(429, "quota")]).await;
    let broken = Mock::start(vec![Reply::error(503, "upstream is down for maintenance")]).await;
    let silent = Mock::start(vec![Reply::Hang]).await;
    let gateway = TestGateway::start(pool).await;

    let a = gateway.provider("a", "openai", &limited_a.url("/v1")).await;
    let b = gateway.provider("b", "openai", &limited_b.url("/v1")).await;
    let c = gateway.provider("c", "openai", &broken.url("/v1")).await;
    let d = gateway.provider("d", "openai", &silent.url("/v1")).await;
    let route = |provider: &str| json!({"provider_id": provider, "model": "m"});

    let (_, all_limited) = gateway.channel(json!({"name": "limited", "routes": [route(&a), route(&b)]})).await;
    let (status, _, body) = gateway.chat_json(&all_limited, user("hi")).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "rate limits everywhere stay a rate limit");
    assert_eq!(body["error"]["code"], "upstream_rate_limited");

    let (_, mixed) = gateway.channel(json!({"name": "mixed", "routes": [route(&a), route(&c)]})).await;
    let (status, headers, body) = gateway.chat_json(&mixed, user("hi")).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert_eq!(body["error"]["code"], "all_providers_failed");
    assert_eq!(body["error"]["type"], "server_error");
    let message = body["error"]["message"].as_str().unwrap();
    assert!(message.contains("All 2 provider attempts failed"), "{message}");
    assert!(message.contains("upstream is down for maintenance"), "{message}");
    assert_eq!(headers["x-aidigest-attempts"], "2");
    assert!(!headers.contains_key("x-aidigest-provider"), "no provider served this");

    let (_, slow) =
        gateway.channel(json!({"name": "slow", "timeout_ms": 1000, "routes": [route(&c), route(&d)]})).await;
    let (status, _, body) = gateway.chat_json(&slow, user("hi")).await;
    assert_eq!(status, StatusCode::GATEWAY_TIMEOUT);
    assert_eq!(body["error"]["code"], "upstream_timeout");

    let logs = gateway.logs(3).await;
    assert_eq!(logs[1]["status_code"], 502);
    assert_eq!(logs[1]["error_kind"], "all_providers_failed");
    assert_eq!(logs[1]["provider_name"], Value::Null);
    assert_eq!(logs[1]["attempt_count"], 2);
}

#[sqlx::test(migrations = "../../migrations")]
async fn round_robin_rotates_through_every_provider(pool: PgPool) {
    let mocks = [Mock::text("a").await, Mock::text("b").await, Mock::text("c").await];
    let gateway = TestGateway::start(pool).await;
    let key =
        channel(&gateway, "round_robin", &[("a", &mocks[0]), ("b", &mocks[1]), ("c", &mocks[2])], &[], json!({})).await;

    let mut order = Vec::new();
    for _ in 0..9 {
        let (status, headers, _) = gateway.chat_json(&key, user("hi")).await;
        assert_eq!(status, StatusCode::OK);
        order.push(headers["x-aidigest-provider"].to_str().unwrap().to_owned());
    }
    assert_eq!(order, ["a", "b", "c", "a", "b", "c", "a", "b", "c"]);
    assert_eq!(mocks.each_ref().map(Mock::hits), [3, 3, 3]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn round_robin_moves_past_a_failing_provider(pool: PgPool) {
    let broken = Mock::start(vec![Reply::error(502, "bad gateway")]).await;
    let healthy = Mock::text("fine").await;
    let gateway = TestGateway::start(pool).await;
    let key = channel(&gateway, "round_robin", &[("broken", &broken), ("ok", &healthy)], &[], json!({})).await;

    for _ in 0..4 {
        let (status, headers, _) = gateway.chat_json(&key, user("hi")).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers["x-aidigest-provider"], "ok");
    }
    assert_eq!(healthy.hits(), 4);
    assert_eq!(broken.hits(), 2, "it still gets its turn, and is skipped past when it fails");
}

#[sqlx::test(migrations = "../../migrations")]
async fn weighted_routing_delivers_the_configured_percentages(pool: PgPool) {
    let mocks = [Mock::text("a").await, Mock::text("b").await, Mock::text("c").await];
    let gateway = TestGateway::start(pool).await;
    let key = channel(
        &gateway,
        "weighted",
        &[("openrouter", &mocks[0]), ("gemini", &mocks[1]), ("anthropic", &mocks[2])],
        &[50, 30, 20],
        json!({}),
    )
    .await;

    let mut first_ten = Vec::new();
    for request in 0..100 {
        let (status, headers, _) = gateway.chat_json(&key, user("hi")).await;
        assert_eq!(status, StatusCode::OK);
        if request < 10 {
            first_ten.push(headers["x-aidigest-provider"].to_str().unwrap().to_owned());
        }
    }
    // Not "about half": the split is exact over any whole cycle...
    assert_eq!(mocks.each_ref().map(Mock::hits), [50, 30, 20]);
    // ...and interleaved, rather than fifty to one provider in a row.
    let longest_run = first_ten.chunk_by(|a, b| a == b).map(<[String]>::len).max().unwrap();
    assert!(longest_run <= 2, "{first_ten:?}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn weighted_routing_falls_back_when_the_chosen_provider_fails(pool: PgPool) {
    let broken = Mock::start(vec![Reply::error(500, "down")]).await;
    let backup = Mock::text("backup").await;
    let unweighted = Mock::text("last resort").await;
    let gateway = TestGateway::start(pool).await;
    let key = channel(
        &gateway,
        "weighted",
        &[("heavy", &broken), ("light", &backup), ("zero", &unweighted)],
        &[80, 20, 0],
        json!({}),
    )
    .await;

    for _ in 0..10 {
        let (status, headers, _) = gateway.chat_json(&key, user("hi")).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers["x-aidigest-provider"], "light");
    }
    assert_eq!(broken.hits(), 8, "the heavy provider is still chosen 80% of the time");
    assert_eq!(backup.hits(), 10, "and every request ends up served by the fallback");
    assert_eq!(unweighted.hits(), 0, "a zero-weight route is only a last resort");
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_circuit_breaker_stops_sending_traffic_to_a_failing_provider(pool: PgPool) {
    let broken = Mock::start(vec![Reply::error(500, "down")]).await;
    let healthy = Mock::text("fine").await;
    let gateway =
        TestGateway::start_with(pool, &[("BREAKER_FAILURE_THRESHOLD", "2"), ("BREAKER_COOLDOWN_MS", "60000")]).await;
    let key = channel(&gateway, "sequential", &[("primary", &broken), ("backup", &healthy)], &[], json!({})).await;

    // Two failures open the breaker...
    for _ in 0..2 {
        let (_, headers, _) = gateway.chat_json(&key, user("hi")).await;
        assert_eq!(headers["x-aidigest-attempts"], "2");
    }
    // ...after which the primary is no longer tried first.
    for _ in 0..5 {
        let (status, headers, _) = gateway.chat_json(&key, user("hi")).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers["x-aidigest-provider"], "backup");
        assert_eq!(headers["x-aidigest-attempts"], "1");
    }
    assert_eq!(broken.hits(), 2);

    let channels = gateway.admin_get("/channels").await;
    let routes = channels["data"][0]["routes"].as_array().unwrap();
    assert_eq!(routes[0]["provider_name"], "primary");
    assert_eq!(routes[0]["health"]["state"], "open");
    assert_eq!(routes[0]["health"]["consecutive_failures"], 2);
    assert!(routes[0]["health"]["cooldown_remaining_ms"].as_u64().unwrap() > 50_000);
    assert_eq!(routes[1]["health"]["state"], "closed");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_cooling_provider_is_still_used_when_it_is_the_only_one_left(pool: PgPool) {
    let flaky = Mock::start(vec![Reply::error(500, "down"), Reply::error(500, "down"), Reply::Text("recovered")]).await;
    let gateway =
        TestGateway::start_with(pool, &[("BREAKER_FAILURE_THRESHOLD", "2"), ("BREAKER_COOLDOWN_MS", "60000")]).await;
    let key = channel(&gateway, "sequential", &[("only", &flaky)], &[], json!({})).await;

    for _ in 0..2 {
        assert_eq!(gateway.chat_json(&key, user("hi")).await.0, StatusCode::BAD_GATEWAY);
    }
    // The breaker is open, but refusing outright would turn a provider's
    // bad minute into a guaranteed outage.
    let (status, _, body) = gateway.chat_json(&key, user("hi")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["choices"][0]["message"]["content"], "recovered");
}

#[sqlx::test(migrations = "../../migrations")]
async fn disabled_providers_and_routes_take_no_traffic(pool: PgPool) {
    let first = Mock::text("first").await;
    let second = Mock::text("second").await;
    let gateway = TestGateway::start(pool).await;
    let a = gateway.provider("a", "openai", &first.url("/v1")).await;
    let b = gateway.provider("b", "openai", &second.url("/v1")).await;
    let (id, key) = gateway
        .channel(json!({"name": "c", "routes": [
            {"provider_id": a, "model": "m"},
            {"provider_id": b, "model": "m"},
        ]}))
        .await;

    let (status, _) = gateway
        .admin_put(
            &format!("/providers/{a}"),
            json!({"name": "a", "kind": "openai", "base_url": first.url("/v1"), "enabled": false}),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let (_, headers, _) = gateway.chat_json(&key, user("hi")).await;
    assert_eq!(headers["x-aidigest-provider"], "b");
    assert_eq!(headers["x-aidigest-attempts"], "1", "a disabled provider is not even attempted");

    let channel = gateway.admin_get(&format!("/channels/{id}")).await;
    assert_eq!(channel["routes"][0]["active"], false);
    assert_eq!(channel["routes"][0]["provider_enabled"], false);
    assert_eq!(channel["routes"][1]["active"], true);

    // Disabling the remaining route leaves the channel with nowhere to go.
    let (status, _) = gateway
        .admin_put(
            &format!("/channels/{id}"),
            json!({"name": "c", "routes": [
                {"provider_id": a, "model": "m"},
                {"provider_id": b, "model": "m", "enabled": false},
            ]}),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(gateway.chat_json(&key, user("hi")).await.0, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!([first.hits(), second.hits()], [0, 1]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn admin_changes_are_live_by_the_time_the_admin_api_answers(pool: PgPool) {
    let old = Mock::text("old").await;
    let new = Mock::text("new").await;
    let gateway = TestGateway::start(pool).await;
    let a = gateway.provider("a", "openai", &old.url("/v1")).await;
    let b = gateway.provider("b", "openai", &new.url("/v1")).await;
    let (id, key) = gateway.channel(json!({"name": "c", "routes": [{"provider_id": a, "model": "m"}]})).await;
    assert_eq!(gateway.chat_json(&key, user("hi")).await.2["choices"][0]["message"]["content"], "old");

    let (status, _) = gateway
        .admin_put(
            &format!("/channels/{id}"),
            json!({"name": "c", "system_prompt": "NEW PROMPT", "routes": [{"provider_id": b, "model": "m2"}]}),
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    // No waiting: the very next request sees the new routing and prompt.
    let (_, _, body) = gateway.chat_json(&key, user("hi")).await;
    assert_eq!(body["choices"][0]["message"]["content"], "new");
    assert_eq!(new.last().body["model"], "m2");
    assert_eq!(new.last().body["messages"][0]["content"], "NEW PROMPT");
    assert_eq!(old.hits(), 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn changes_made_outside_this_instance_arrive_through_notifications(pool: PgPool) {
    let mock = Mock::text("ok").await;
    let gateway = TestGateway::start(pool.clone()).await;
    let key = gateway.simple_channel(&mock).await;

    // Another instance, or an operator with psql: nothing tells this gateway
    // about the change except PostgreSQL's notification.
    sqlx::query("UPDATE channels SET system_prompt = 'SET IN SQL'").execute(&pool).await.unwrap();

    let deadline = Instant::now() + Duration::from_secs(5);
    let applied =
        || gateway.state.cache.channels().iter().any(|channel| channel.system_prompt.as_deref() == Some("SET IN SQL"));
    while !applied() {
        assert!(Instant::now() < deadline, "the change never reached the routing snapshot");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    gateway.chat(&key, user("hi")).await;
    assert_eq!(mock.last().body["messages"][0], json!({"role": "system", "content": "SET IN SQL"}));
}

#[sqlx::test(migrations = "../../migrations")]
async fn regenerating_a_key_revokes_the_old_one_immediately(pool: PgPool) {
    let mock = Mock::text("ok").await;
    let gateway = TestGateway::start(pool.clone()).await;
    let provider = gateway.provider("primary", "openai", &mock.url("/v1")).await;
    let (id, old_key) =
        gateway.channel(json!({"name": "c", "routes": [{"provider_id": provider, "model": "m"}]})).await;
    assert_eq!(gateway.chat_json(&old_key, user("hi")).await.0, StatusCode::OK);

    let (status, rotated) = gateway.admin_post(&format!("/channels/{id}/regenerate-key"), json!({})).await;
    assert_eq!(status, StatusCode::OK);
    let new_key = rotated["api_key"].as_str().unwrap();
    assert_ne!(new_key, old_key);
    assert!(new_key.starts_with("aid_"));
    assert_eq!(rotated["key_prefix"].as_str().unwrap(), &new_key[..12]);

    assert_eq!(gateway.chat_json(&old_key, user("hi")).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(gateway.chat_json(new_key, user("hi")).await.0, StatusCode::OK);

    // Only a digest of the key is stored.
    let (hash, prefix): (Vec<u8>, String) =
        sqlx::query_as("SELECT key_hash, key_prefix FROM channels").fetch_one(&pool).await.unwrap();
    assert_eq!(hash, gateway_core::crypto::hash_api_key(new_key));
    assert_eq!(prefix, &new_key[..12]);
    let dump: String =
        sqlx::query_scalar("SELECT row_to_json(c)::text FROM channels c").fetch_one(&pool).await.unwrap();
    assert!(!dump.contains(&new_key[12..]), "the key itself is nowhere in the row");
}
