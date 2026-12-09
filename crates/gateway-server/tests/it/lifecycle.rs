//! The audit pipeline under pressure, and a clean shutdown.

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use http::StatusCode;
use serde_json::json;
use sqlx::PgPool;

use crate::common::{Mock, Reply, TestGateway, stream_text, user};

/// Holds a lock that makes every write to (and read of) the audit table wait,
/// which is what a stalled database looks like from the gateway.
async fn stall_audit_table(pool: &PgPool) -> sqlx::Transaction<'static, sqlx::Postgres> {
    let mut transaction = pool.begin().await.unwrap();
    sqlx::query("LOCK TABLE gateway_logs IN ACCESS EXCLUSIVE MODE").execute(&mut *transaction).await.unwrap();
    transaction
}

#[sqlx::test(migrations = "../../migrations")]
async fn responses_never_wait_for_the_audit_log(pool: PgPool) {
    let mock = Mock::start(vec![Reply::Text("ok"), Reply::stream(&["still ", "fine"]), Reply::Text("ok")]).await;
    let gateway = TestGateway::start(pool.clone()).await;
    let key = gateway.simple_channel(&mock).await;

    let stalled = stall_audit_table(&pool).await;

    // With the audit table unwritable, clients notice nothing.
    let started = Instant::now();
    let (status, _, body) = gateway.chat_json(&key, user("hi")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["choices"][0]["message"]["content"], "ok");
    let (status, _, events) = gateway.chat_stream(&key, user("hi")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(stream_text(&events), "still fine");
    for _ in 0..30 {
        assert_eq!(gateway.chat(&key, user("hi")).await.status(), StatusCode::OK);
    }
    let elapsed = started.elapsed();
    assert!(elapsed < Duration::from_secs(3), "32 requests took {elapsed:?} with the audit table locked");

    // Give the writer every chance to have written something: it cannot.
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(gateway.state.metrics.logs_written.load(Ordering::Relaxed), 0);

    // Once the database is back, nothing has been lost.
    stalled.rollback().await.unwrap();
    let logs = gateway.logs(32).await;
    assert_eq!(logs.len(), 32);
    assert!(logs.iter().all(|log| log["status_code"] == 200));
    assert_eq!(gateway.state.metrics.logs_dropped.load(Ordering::Relaxed), 0);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_full_audit_queue_drops_events_but_never_requests(pool: PgPool) {
    let mock = Mock::text("ok").await;
    let gateway = TestGateway::start_with(pool.clone(), &[("LOG_QUEUE_CAPACITY", "16"), ("LOG_BATCH_SIZE", "8")]).await;
    let key = gateway.simple_channel(&mock).await;
    let metrics = &gateway.state.metrics;

    let stalled = stall_audit_table(&pool).await;
    for _ in 0..100 {
        assert_eq!(gateway.chat(&key, user("hi")).await.status(), StatusCode::OK);
    }
    assert_eq!(mock.hits(), 100, "every request was served");
    stalled.rollback().await.unwrap();

    // Every event was either stored or counted as dropped; none vanished and
    // none made a request wait.
    let deadline = Instant::now() + Duration::from_secs(10);
    let accounted = || metrics.logs_written.load(Ordering::Relaxed) + metrics.logs_dropped.load(Ordering::Relaxed);
    while accounted() < 100 {
        assert!(Instant::now() < deadline, "only {} of 100 events accounted for", accounted());
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let (written, dropped) =
        (metrics.logs_written.load(Ordering::Relaxed), metrics.logs_dropped.load(Ordering::Relaxed));
    assert_eq!(written + dropped, 100);
    // The queue holds 16 and the writer was holding at most one batch of 8.
    assert!((1..=24).contains(&written), "{written} written");
    let stored: i64 = sqlx::query_scalar("SELECT count(*) FROM gateway_logs").fetch_one(&pool).await.unwrap();
    assert_eq!(stored as u64, written);

    // The operator can see that it happened.
    let live = gateway.admin_get("/stats/overview?window=1h").await["live"].clone();
    assert_eq!(live["logs_dropped"], dropped);
    assert_eq!(live["log_queue_capacity"], 16);
}

#[sqlx::test(migrations = "../../migrations")]
async fn audit_rows_are_inserted_in_batches(pool: PgPool) {
    let mock = Mock::text("ok").await;
    let gateway =
        TestGateway::start_with(pool.clone(), &[("LOG_BATCH_SIZE", "50"), ("LOG_FLUSH_INTERVAL_MS", "100")]).await;
    let key = gateway.simple_channel(&mock).await;

    let statuses: Vec<StatusCode> = futures_util::stream::iter(0..300)
        .map(|_| async { gateway.chat(&key, user("hi")).await.status() })
        .buffer_unordered(40)
        .collect()
        .await;
    assert!(statuses.iter().all(|status| *status == StatusCode::OK));

    let deadline = Instant::now() + Duration::from_secs(10);
    while gateway.state.metrics.logs_written.load(Ordering::Relaxed) < 300 {
        assert!(Instant::now() < deadline, "the audit log never caught up");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(gateway.state.metrics.logs_dropped.load(Ordering::Relaxed), 0);

    // Rows written by one statement share a transaction id, so counting the
    // distinct ids counts the INSERTs.
    let (rows, inserts, largest): (i64, i64, i64) = sqlx::query_as(
        "SELECT sum(n)::bigint, count(*)::bigint, max(n)::bigint
         FROM (SELECT count(*) AS n FROM gateway_logs GROUP BY xmin::text) AS batches",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(rows, 300);
    assert!(largest <= 50, "a batch of {largest} exceeds LOG_BATCH_SIZE");
    assert!((6..=60).contains(&inserts), "300 rows took {inserts} INSERT statements");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_graceful_shutdown_finishes_streams_and_flushes_the_log(pool: PgPool) {
    let mock = Mock::start(vec![Reply::Stream(vec!["slow ", "but ", "whole"], Duration::from_millis(120))]).await;
    // A flush interval this long means nothing is written unless shutdown does it.
    let gateway = TestGateway::start_with(pool.clone(), &[("LOG_FLUSH_INTERVAL_MS", "60000")]).await;
    let key = gateway.simple_channel(&mock).await;
    let (http, base) = (gateway.http.clone(), gateway.base.clone());

    let mut request = user("hi");
    request["stream"] = json!(true);
    let pending = http.post(format!("{base}/v1/chat/completions")).header("x-api-key", &key).json(&request).send();
    let in_flight = tokio::spawn(async move { pending.await.unwrap().text().await.unwrap() });
    // Let the stream get going before asking the gateway to stop.
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert_eq!(gateway.state.metrics.in_flight(), 1);

    gateway.shutdown().await;

    // The request that was in progress ran to its end...
    let body = in_flight.await.unwrap();
    assert!(body.contains("whole") && body.ends_with("data: [DONE]\n\n"), "{body}");
    // ...its audit row was written on the way out...
    let stored: Vec<(i32, Option<String>)> =
        sqlx::query_as("SELECT status_code, response_preview FROM gateway_logs").fetch_all(&pool).await.unwrap();
    assert_eq!(stored, [(200, Some("slow but whole".to_owned()))]);
    // ...and the port is closed.
    assert!(http.get(format!("{base}/healthz")).send().await.is_err());
}
