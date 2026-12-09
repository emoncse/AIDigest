//! Test fixtures: a gateway under test and scripted upstream providers.

#![allow(dead_code)]

use std::convert::Infallible;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::{Request, State};
use axum::response::Response;
use futures_util::StreamExt;
use gateway_server::Gateway;
use gateway_server::config::Config;
use gateway_server::state::AppState;
use http::header::{AUTHORIZATION, CONTENT_TYPE};
use http::{HeaderMap, StatusCode};
use parking_lot::Mutex;
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::net::TcpListener;
use tokio::task::{AbortHandle, JoinHandle};

pub const ADMIN_TOKEN: &str = "test-admin-token-0123456789";

// ---------------------------------------------------------------------------
// The gateway under test
// ---------------------------------------------------------------------------

pub struct TestGateway {
    pub base: String,
    pub state: AppState,
    pub http: reqwest::Client,
    gateway: Option<Gateway>,
    server: Option<JoinHandle<()>>,
}

impl Drop for TestGateway {
    fn drop(&mut self) {
        // Background tasks hold database connections; sqlx waits for those
        // before it lets the test finish.
        self.state.draining.cancel();
        self.state.shutdown.cancel();
        if let Some(server) = &self.server {
            server.abort();
        }
    }
}

pub fn config(overrides: &[(&str, &str)]) -> Config {
    let defaults = [
        ("DATABASE_URL", "postgres://unused-in-tests/aidigest"),
        ("MASTER_KEY", "MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY="),
        ("ADMIN_TOKEN", ADMIN_TOKEN),
        // Fast flushes keep the tests quick; batching itself is tested separately.
        ("LOG_FLUSH_INTERVAL_MS", "20"),
        // Off unless a test is about the breaker, so that one test's failures
        // cannot reorder another assertion's routes.
        ("BREAKER_FAILURE_THRESHOLD", "0"),
        // A test that is over should not wait long for stragglers.
        ("SHUTDOWN_GRACE_SECS", "2"),
    ];
    Config::from_lookup(|name| {
        overrides.iter().chain(defaults.iter()).find(|(key, _)| *key == name).map(|(_, value)| (*value).to_owned())
    })
    .expect("test configuration is valid")
}

impl TestGateway {
    pub async fn start(pool: PgPool) -> Self {
        Self::start_with(pool, &[]).await
    }

    pub async fn start_with(pool: PgPool, overrides: &[(&str, &str)]) -> Self {
        let gateway = Gateway::start(config(overrides), pool).await.expect("gateway starts");
        let state = gateway.state().clone();
        let router = gateway.router();

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let base = format!("http://{}", listener.local_addr().expect("local address"));
        // Wired the way `gateway_server::run` wires it: the drain signal is
        // what stops the accept loop.
        let server = tokio::spawn(gateway_server::server::serve(
            listener,
            router,
            None,
            state.draining.clone().cancelled_owned(),
            state.config.shutdown_grace,
        ));

        Self {
            base,
            state,
            http: reqwest::Client::builder().build().expect("client"),
            gateway: Some(gateway),
            server: Some(server),
        }
    }

    /// A graceful stop, in the order the binary does it: stop accepting and
    /// let connections drain, then flush the audit log.
    pub async fn shutdown(mut self) {
        self.state.draining.cancel();
        if let Some(server) = self.server.take() {
            server.await.expect("the accept loop ends cleanly");
        }
        if let Some(gateway) = self.gateway.take() {
            gateway.shutdown().await;
        }
    }

    pub fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    // --- admin API -------------------------------------------------------

    pub fn admin(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        self.http.request(method, self.url(&format!("/api/admin{path}"))).bearer_auth(ADMIN_TOKEN)
    }

    pub async fn admin_get(&self, path: &str) -> Value {
        let response = self.admin(reqwest::Method::GET, path).send().await.expect("admin GET");
        assert!(response.status().is_success(), "GET {path} -> {}", response.status());
        response.json().await.expect("admin JSON")
    }

    pub async fn admin_post(&self, path: &str, body: Value) -> (StatusCode, Value) {
        let response = self.admin(reqwest::Method::POST, path).json(&body).send().await.expect("admin POST");
        let status = response.status();
        (status, response.json().await.unwrap_or(Value::Null))
    }

    pub async fn admin_put(&self, path: &str, body: Value) -> (StatusCode, Value) {
        let response = self.admin(reqwest::Method::PUT, path).json(&body).send().await.expect("admin PUT");
        let status = response.status();
        (status, response.json().await.unwrap_or(Value::Null))
    }

    pub async fn admin_delete(&self, path: &str) -> (StatusCode, Value) {
        let response = self.admin(reqwest::Method::DELETE, path).send().await.expect("admin DELETE");
        let status = response.status();
        (status, response.json().await.unwrap_or(Value::Null))
    }

    /// Registers a provider and returns its id.
    pub async fn provider(&self, name: &str, kind: &str, base_url: &str) -> String {
        let body = json!({"name": name, "kind": kind, "base_url": base_url, "api_key": format!("sk-{name}-secret")});
        let (status, provider) = self.admin_post("/providers", body).await;
        assert_eq!(status, StatusCode::CREATED, "{provider}");
        provider["id"].as_str().expect("provider id").to_owned()
    }

    /// Creates a channel and returns `(id, api_key)`.
    pub async fn channel(&self, body: Value) -> (String, String) {
        let (status, channel) = self.admin_post("/channels", body).await;
        assert_eq!(status, StatusCode::CREATED, "{channel}");
        (
            channel["id"].as_str().expect("channel id").to_owned(),
            channel["api_key"].as_str().expect("channel key").to_owned(),
        )
    }

    /// A channel that sends everything to one mock, in OpenAI format.
    pub async fn simple_channel(&self, mock: &Mock) -> String {
        let provider = self.provider("primary", "openai", &mock.url("/v1")).await;
        let body = json!({"name": "default", "routes": [{"provider_id": provider, "model": "mock-model"}]});
        self.channel(body).await.1
    }

    // --- client API ------------------------------------------------------

    pub async fn chat(&self, key: &str, body: Value) -> reqwest::Response {
        self.http
            .post(self.url("/v1/chat/completions"))
            .header("x-api-key", key)
            .json(&body)
            .send()
            .await
            .expect("chat request")
    }

    pub async fn chat_json(&self, key: &str, body: Value) -> (StatusCode, HeaderMap, Value) {
        let response = self.chat(key, body).await;
        let (status, headers) = (response.status(), response.headers().clone());
        (status, headers, response.json().await.expect("JSON body"))
    }

    /// Sends a streaming request and returns the `data:` payloads in order.
    pub async fn chat_stream(&self, key: &str, mut body: Value) -> (StatusCode, HeaderMap, Vec<String>) {
        body["stream"] = Value::Bool(true);
        let response = self.chat(key, body).await;
        let (status, headers) = (response.status(), response.headers().clone());
        (status, headers, sse_data(&response.text().await.expect("stream body")))
    }

    // --- audit log -------------------------------------------------------

    /// Waits until the audit log holds at least `count` rows, then returns
    /// them all in full, oldest first. The writer is asynchronous by design,
    /// so tests have to wait for it.
    pub async fn logs(&self, count: usize) -> Vec<Value> {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            let page = self.admin_get("/logs?limit=200").await;
            let rows = page["data"].as_array().cloned().unwrap_or_default();
            if rows.len() >= count {
                let mut details = Vec::with_capacity(rows.len());
                for row in rows.iter().rev() {
                    let id = row["id"].as_str().expect("log id");
                    details.push(self.admin_get(&format!("/logs/{id}")).await);
                }
                return details;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "expected {count} audit rows, found {} after 10 s",
                rows.len()
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    pub async fn last_log(&self, count: usize) -> Value {
        self.logs(count).await.pop().expect("at least one audit row")
    }
}

pub fn user(text: &str) -> Value {
    json!({"model": "client-model", "messages": [{"role": "user", "content": text}]})
}

/// The `data:` payload of every event in an SSE body. Comments are skipped.
pub fn sse_data(body: &str) -> Vec<String> {
    body.split("\n\n")
        .filter_map(|event| {
            let data: Vec<&str> = event.lines().filter_map(|line| line.strip_prefix("data: ")).collect();
            (!data.is_empty()).then(|| data.join("\n"))
        })
        .collect()
}

/// The text a stream of OpenAI chunks adds up to.
pub fn stream_text(events: &[String]) -> String {
    events
        .iter()
        .filter_map(|data| serde_json::from_str::<Value>(data).ok())
        .filter_map(|chunk| chunk["choices"][0]["delta"]["content"].as_str().map(str::to_owned))
        .collect()
}

// ---------------------------------------------------------------------------
// A scripted upstream provider
// ---------------------------------------------------------------------------

/// What a mock answers with. The n-th request gets the n-th reply; the last
/// reply repeats.
#[derive(Clone, Debug)]
pub enum Reply {
    /// An OpenAI-format completion with this text.
    Text(&'static str),
    /// An OpenAI-format stream of these tokens, with a pause before each.
    Stream(Vec<&'static str>, Duration),
    /// A complete stream that goes quiet for a while after its last token,
    /// before it finishes.
    Gap(Vec<&'static str>, Duration),
    /// A stream that sends these tokens and then just ends: no finish
    /// reason, no `[DONE]`.
    Unfinished(Vec<&'static str>),
    /// A stream that sends these tokens and then drops the connection.
    Broken(Vec<&'static str>),
    /// A stream that sends these tokens and then goes silent, connection open.
    Stall(Vec<&'static str>),
    Status(u16, Value),
    /// Accepts the request and never answers.
    Hang,
    /// Any body, verbatim.
    Raw {
        status: u16,
        content_type: &'static str,
        body: String,
    },
}

impl Reply {
    pub fn stream(tokens: &[&'static str]) -> Self {
        Self::Stream(tokens.to_vec(), Duration::ZERO)
    }

    pub fn error(status: u16, message: &str) -> Self {
        Self::Status(status, json!({"error": {"message": message, "type": "mock_error", "code": "mock_code"}}))
    }

    pub fn sse(body: impl Into<String>) -> Self {
        Self::Raw { status: 200, content_type: "text/event-stream", body: body.into() }
    }

    pub fn json(body: Value) -> Self {
        Self::Raw { status: 200, content_type: "application/json", body: body.to_string() }
    }
}

#[derive(Clone, Debug)]
pub struct Seen {
    pub method: String,
    pub path: String,
    pub headers: HeaderMap,
    pub body: Value,
}

impl Seen {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|value| value.to_str().ok())
    }

    pub fn bearer(&self) -> Option<&str> {
        self.headers.get(AUTHORIZATION)?.to_str().ok()?.strip_prefix("Bearer ")
    }
}

struct MockState {
    script: Vec<Reply>,
    seen: Mutex<Vec<Seen>>,
    /// Set when a streamed reply was abandoned by the caller before its end.
    abandoned: AtomicBool,
    /// Requests that are currently being answered.
    open: AtomicUsize,
}

pub struct Mock {
    address: std::net::SocketAddr,
    state: Arc<MockState>,
    task: AbortHandle,
}

impl Drop for Mock {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Mock {
    pub async fn start(script: Vec<Reply>) -> Self {
        assert!(!script.is_empty(), "a mock needs at least one reply");
        let state = Arc::new(MockState {
            script,
            seen: Mutex::new(Vec::new()),
            abandoned: AtomicBool::new(false),
            open: AtomicUsize::new(0),
        });
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind mock");
        let address = listener.local_addr().expect("mock address");
        let app = axum::Router::new().fallback(answer).with_state(state.clone());
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Self { address, state, task: task.abort_handle() }
    }

    pub async fn text(text: &'static str) -> Self {
        Self::start(vec![Reply::Text(text)]).await
    }

    pub fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.address)
    }

    pub fn hits(&self) -> usize {
        self.state.seen.lock().len()
    }

    pub fn seen(&self) -> Vec<Seen> {
        self.state.seen.lock().clone()
    }

    pub fn last(&self) -> Seen {
        self.state.seen.lock().last().cloned().expect("the mock was called")
    }

    /// Whether a caller walked away from a streamed reply.
    pub fn was_abandoned(&self) -> bool {
        self.state.abandoned.load(Ordering::SeqCst)
    }
}

pub fn completion(text: &str) -> Value {
    json!({
        "id": "chatcmpl-mock",
        "object": "chat.completion",
        "created": 1_700_000_000,
        "model": "mock-model-v1",
        "choices": [{"index": 0, "message": {"role": "assistant", "content": text}, "finish_reason": "stop"}],
        "usage": {"prompt_tokens": 11, "completion_tokens": 7, "total_tokens": 18}
    })
}

fn chunk(delta: Value, finish_reason: Option<&str>) -> String {
    let chunk = json!({
        "id": "chatcmpl-mock",
        "object": "chat.completion.chunk",
        "created": 1_700_000_000,
        "model": "mock-model-v1",
        "choices": [{"index": 0, "delta": delta, "finish_reason": finish_reason}]
    });
    format!("data: {chunk}\n\n")
}

/// The frames of an OpenAI-format stream. With `finish`, it ends the way a
/// real one does: finish chunk, usage chunk if it was asked for, `[DONE]`.
fn openai_frames(tokens: &[&'static str], finish: bool, with_usage: bool) -> Vec<String> {
    let mut frames = vec![chunk(json!({"role": "assistant", "content": ""}), None)];
    frames.extend(tokens.iter().map(|token| chunk(json!({"content": token}), None)));
    if finish {
        frames.push(chunk(json!({}), Some("stop")));
        if with_usage {
            let usage = json!({
                "id": "chatcmpl-mock", "object": "chat.completion.chunk", "created": 1_700_000_000,
                "model": "mock-model-v1", "choices": [],
                "usage": {"prompt_tokens": 11, "completion_tokens": tokens.len(), "total_tokens": 11 + tokens.len()}
            });
            frames.push(format!("data: {usage}\n\n"));
        }
        frames.push("data: [DONE]\n\n".to_owned());
    }
    frames
}

/// Flags the reply as abandoned if it is dropped before it has finished.
struct AbandonGuard {
    state: Arc<MockState>,
    finished: bool,
}

impl Drop for AbandonGuard {
    fn drop(&mut self) {
        self.state.open.fetch_sub(1, Ordering::SeqCst);
        if !self.finished {
            self.state.abandoned.store(true, Ordering::SeqCst);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Ending {
    /// The response ends normally after the last frame.
    Close,
    /// The connection is dropped after the last frame.
    Cut,
    /// Nothing more is sent and the connection stays open.
    Silence,
}

/// Streams `frames`, waiting `pause(index)` before each one.
fn streamed(
    state: Arc<MockState>,
    frames: Vec<String>,
    pause: impl Fn(usize) -> Duration + Send + 'static,
    ending: Ending,
) -> Response {
    state.open.fetch_add(1, Ordering::SeqCst);
    let guard = AbandonGuard { state, finished: false };
    let total = frames.len();
    let frames = futures_util::stream::iter(frames.into_iter().enumerate()).then(move |(index, frame)| {
        let pause = pause(index);
        async move {
            if !pause.is_zero() {
                tokio::time::sleep(pause).await;
            }
            (index, frame)
        }
    });
    let body = futures_util::stream::unfold((Box::pin(frames), guard), move |(mut frames, mut guard)| async move {
        match frames.next().await {
            Some((index, frame)) => {
                if index + 1 == total && ending == Ending::Close {
                    guard.finished = true;
                }
                Some((Ok::<Bytes, std::io::Error>(Bytes::from(frame)), (frames, guard)))
            }
            None if guard.finished => None,
            None => match ending {
                Ending::Close => None,
                Ending::Cut => {
                    // An error from the body makes the server drop the
                    // connection instead of ending the response properly. The
                    // pause lets the frames before it reach the wire first;
                    // otherwise they are dropped along with the connection.
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    guard.finished = true;
                    Some((Err(std::io::Error::other("mock connection cut")), (frames, guard)))
                }
                Ending::Silence => std::future::pending().await,
            },
        }
    });
    Response::builder()
        .header(CONTENT_TYPE, "text/event-stream")
        .body(Body::from_stream(body))
        .expect("stream response")
}

async fn answer(State(state): State<Arc<MockState>>, request: Request) -> Result<Response, Infallible> {
    let (parts, body) = request.into_parts();
    let bytes = axum::body::to_bytes(body, 64 * 1024 * 1024).await.unwrap_or_default();
    let body: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    let with_usage = body["stream_options"]["include_usage"].as_bool().unwrap_or(false);

    let reply = {
        let mut seen = state.seen.lock();
        let index = seen.len().min(state.script.len() - 1);
        seen.push(Seen {
            method: parts.method.to_string(),
            path: parts.uri.path_and_query().map_or_else(String::new, ToString::to_string),
            headers: parts.headers.clone(),
            body,
        });
        state.script[index].clone()
    };

    let json_response = |status: u16, body: String| {
        Response::builder()
            .status(status)
            .header(CONTENT_TYPE, "application/json")
            .body(Body::from(body))
            .expect("json response")
    };

    Ok(match reply {
        Reply::Text(text) => json_response(200, completion(text).to_string()),
        Reply::Stream(tokens, pause) => {
            streamed(state, openai_frames(&tokens, true, with_usage), move |_| pause, Ending::Close)
        }
        Reply::Gap(tokens, gap) => {
            // The role chunk and the tokens come first; the finish chunk is
            // the frame right after them.
            let finish = tokens.len() + 1;
            let pause = move |index| if index == finish { gap } else { Duration::ZERO };
            streamed(state, openai_frames(&tokens, true, with_usage), pause, Ending::Close)
        }
        Reply::Unfinished(tokens) => {
            streamed(state, openai_frames(&tokens, false, false), |_| Duration::ZERO, Ending::Close)
        }
        Reply::Broken(tokens) => streamed(state, openai_frames(&tokens, false, false), |_| Duration::ZERO, Ending::Cut),
        Reply::Stall(tokens) => {
            streamed(state, openai_frames(&tokens, false, false), |_| Duration::ZERO, Ending::Silence)
        }
        Reply::Status(status, body) => json_response(status, body.to_string()),
        Reply::Hang => std::future::pending().await,
        Reply::Raw { status, content_type, body } => Response::builder()
            .status(status)
            .header(CONTENT_TYPE, content_type)
            .body(Body::from(body))
            .expect("raw response"),
    })
}
