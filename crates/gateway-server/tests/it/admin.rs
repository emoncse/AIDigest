//! The control plane: authentication, the provider vault, channels, the audit
//! log, statistics, the live feed and the playground.

use std::time::Duration;

use http::StatusCode;
use reqwest::Method;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use crate::common::{ADMIN_TOKEN, Mock, Reply, TestGateway, sse_data, user};

/// The URL of a port nothing is listening on.
async fn dead_url() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    format!("http://{}/v1", listener.local_addr().unwrap())
}

async fn json_of(response: reqwest::Response) -> (StatusCode, Value) {
    let status = response.status();
    (status, response.json().await.unwrap_or(Value::Null))
}

// ---------------------------------------------------------------------------
// Authentication
// ---------------------------------------------------------------------------

#[sqlx::test(migrations = "../../migrations")]
async fn the_admin_api_is_closed_without_the_admin_token(pool: PgPool) {
    let gateway = TestGateway::start(pool).await;
    let url = gateway.url("/api/admin/providers");

    let anonymous = gateway.http.get(&url).send().await.unwrap();
    assert_eq!(anonymous.headers()["cache-control"], "no-store");
    let (status, body) = json_of(anonymous).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"]["code"], "admin_auth_required");

    let wrong = gateway.http.get(&url).bearer_auth("not-the-admin-token-000000").send().await.unwrap();
    assert_eq!(wrong.status(), StatusCode::UNAUTHORIZED);

    // A channel key is not an admin credential.
    let mock = Mock::text("ok").await;
    let key = gateway.simple_channel(&mock).await;
    let with_channel_key = gateway.http.get(&url).bearer_auth(&key).header("x-api-key", &key).send().await.unwrap();
    assert_eq!(with_channel_key.status(), StatusCode::UNAUTHORIZED);

    let right = gateway.http.get(&url).bearer_auth(ADMIN_TOKEN).send().await.unwrap();
    assert_eq!(right.status(), StatusCode::OK);
    assert_eq!(right.headers()["cache-control"], "no-store");

    for path in ["/channels", "/logs", "/stats/overview", "/events", "/meta"] {
        let response = gateway.http.get(gateway.url(&format!("/api/admin{path}"))).send().await.unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{path}");
    }

    // Asking whether one is signed in is not an error either way.
    let session: Value =
        gateway.http.get(gateway.url("/api/admin/auth/session")).send().await.unwrap().json().await.unwrap();
    assert_eq!(session, json!({"authenticated": false}));
}

#[sqlx::test(migrations = "../../migrations")]
async fn signing_in_exchanges_the_token_for_a_session_cookie(pool: PgPool) {
    let gateway = TestGateway::start(pool).await;
    let login = gateway.url("/api/admin/auth/login");
    let providers = gateway.url("/api/admin/providers");

    let refused = gateway.http.post(&login).json(&json!({"token": "wrong-token-000000000"})).send().await.unwrap();
    assert!(refused.headers().get("set-cookie").is_none());
    let (status, body) = json_of(refused).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"]["code"], "invalid_admin_token");

    let accepted = gateway.http.post(&login).json(&json!({"token": ADMIN_TOKEN})).send().await.unwrap();
    assert_eq!(accepted.status(), StatusCode::OK);
    let set_cookie = accepted.headers()["set-cookie"].to_str().unwrap().to_owned();
    let body: Value = accepted.json().await.unwrap();
    assert_eq!(body["authenticated"], true);
    assert!(body["expires_at"].is_string());

    // Not readable by scripts, never sent cross-site, scoped to the admin API.
    let attributes: Vec<&str> = set_cookie.split("; ").collect();
    assert!(attributes[0].starts_with("aidigest_session=v1."), "{set_cookie}");
    for attribute in ["Path=/api/admin", "HttpOnly", "SameSite=Strict", "Max-Age=43200"] {
        assert!(attributes.contains(&attribute), "{attribute} missing from {set_cookie}");
    }
    assert!(!attributes.contains(&"Secure"), "plain HTTP in this test; over TLS the flag is set");
    assert!(!set_cookie.contains(ADMIN_TOKEN), "the cookie is not the token");
    let cookie = attributes[0].to_owned();

    let with_cookie = gateway.http.get(&providers).header("cookie", &cookie).send().await.unwrap();
    assert_eq!(with_cookie.status(), StatusCode::OK);
    let session: Value = gateway
        .http
        .get(gateway.url("/api/admin/auth/session"))
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(session["authenticated"], true);
    assert_eq!(session["expires_at"], body["expires_at"]);

    // A forged or altered cookie is worthless.
    let forged = format!("{}0", cookie);
    let response = gateway.http.get(&providers).header("cookie", forged).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

    // Writes authenticated by cookie must come from the dashboard's own origin.
    let new_provider = json!({"name": "p", "kind": "openai", "api_key": "sk-test-0000000000000000"});
    let cross_site = gateway
        .http
        .post(&providers)
        .header("cookie", &cookie)
        .header("origin", "https://evil.example")
        .json(&new_provider)
        .send()
        .await
        .unwrap();
    let (status, body) = json_of(cross_site).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["error"]["code"], "cross_origin_request");
    assert_eq!(gateway.admin_get("/providers").await["data"], json!([]), "nothing was created");

    let same_origin = gateway
        .http
        .post(&providers)
        .header("cookie", &cookie)
        .header("origin", &gateway.base)
        .json(&new_provider)
        .send()
        .await
        .unwrap();
    assert_eq!(same_origin.status(), StatusCode::CREATED);

    // Signing out clears the cookie and stops it from working.
    let logout =
        gateway.http.post(gateway.url("/api/admin/auth/logout")).header("cookie", &cookie).send().await.unwrap();
    assert_eq!(logout.status(), StatusCode::OK);
    let cleared = logout.headers()["set-cookie"].to_str().unwrap();
    assert!(cleared.starts_with("aidigest_session=;") && cleared.contains("Max-Age=0"), "{cleared}");
    let after = gateway.http.get(&providers).header("cookie", &cookie).send().await.unwrap();
    assert_eq!(after.status(), StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrations = "../../migrations")]
async fn repeated_failed_sign_ins_lock_the_address_out(pool: PgPool) {
    let gateway = TestGateway::start(pool).await;
    let login = gateway.url("/api/admin/auth/login");
    let attempt = |token: &'static str| gateway.http.post(&login).json(&json!({"token": token})).send();

    for _ in 0..8 {
        assert_eq!(attempt("guess-guess-guess-guess").await.unwrap().status(), StatusCode::UNAUTHORIZED);
    }
    let locked = attempt("guess-guess-guess-guess").await.unwrap();
    assert_eq!(locked.status(), StatusCode::TOO_MANY_REQUESTS);
    let retry_after: u64 = locked.headers()["retry-after"].to_str().unwrap().parse().unwrap();
    assert!((1..=300).contains(&retry_after));

    // Even the right token has to wait: otherwise the lock-out would tell a
    // guesser which attempt was correct.
    assert_eq!(attempt(ADMIN_TOKEN).await.unwrap().status(), StatusCode::TOO_MANY_REQUESTS);
    // Scripts that hold the token are not affected by someone else's guessing.
    assert_eq!(gateway.admin_get("/providers").await["data"], json!([]));
}

// ---------------------------------------------------------------------------
// Providers
// ---------------------------------------------------------------------------

#[sqlx::test(migrations = "../../migrations")]
async fn provider_keys_go_into_the_vault_and_never_come_back_out(pool: PgPool) {
    let mock = Mock::text("ok").await;
    let gateway = TestGateway::start(pool.clone()).await;
    let secret = "sk-live-4f9a2c7d1e8b3a6f";

    let new =
        json!({"name": "Primary", "kind": "openai", "base_url": format!("{}/", mock.url("/v1")), "api_key": secret});
    let (status, created) = gateway.admin_post("/providers", new).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let id = created["id"].as_str().unwrap().to_owned();
    assert_eq!(created["name"], "Primary");
    assert_eq!(created["kind"], "openai");
    assert_eq!(created["kind_label"], "OpenAI");
    assert_eq!(created["base_url"], mock.url("/v1"), "stored without the trailing slash");
    assert_eq!(created["effective_base_url"], mock.url("/v1"));
    assert_eq!(created["api_key_hint"], "sk-…3a6f");
    assert_eq!(created["key_ok"], true);
    assert_eq!(created["enabled"], true);
    assert_eq!(created["route_count"], 0);
    assert_eq!(created["last_test"], Value::Null);

    // No response carries the key, or enough of it to matter.
    let listed = gateway.admin_get("/providers").await;
    let fetched = gateway.admin_get(&format!("/providers/{id}")).await;
    assert_eq!(listed["data"][0], fetched);
    for body in [&created, &listed, &fetched] {
        let text = body.to_string();
        assert!(!text.contains(secret) && !text.contains("4f9a2c7d"), "{text}");
        assert!(body.get("api_key").is_none());
    }

    // At rest it is AES-256-GCM ciphertext: version, nonce, data, tag.
    let (sealed, row): (Vec<u8>, String) =
        sqlx::query_as("SELECT api_key_enc, row_to_json(p)::text FROM providers p").fetch_one(&pool).await.unwrap();
    assert_eq!(sealed.len(), 1 + 12 + secret.len() + 16);
    assert!(!sealed.windows(secret.len()).any(|window| window == secret.as_bytes()));
    assert!(!row.contains(secret));
    // Only the master key opens it, and only for the row it was sealed for.
    let provider_id: Uuid = id.parse().unwrap();
    assert_eq!(gateway.state.vault.open(&sealed, provider_id.as_bytes()).unwrap().expose(), secret);
    assert!(gateway.state.vault.open(&sealed, Uuid::nil().as_bytes()).is_err());

    // The gateway itself can use it.
    let (channel_id, key) = gateway.channel(json!({"name": "c", "routes": [{"provider_id": id, "model": "m"}]})).await;
    gateway.chat(&key, user("hi")).await;
    assert_eq!(mock.last().bearer(), Some(secret));
    assert_eq!(gateway.admin_get(&format!("/providers/{id}")).await["route_count"], 1);

    // Editing without a key keeps the stored one...
    let path = format!("/providers/{id}");
    let (status, updated) =
        gateway.admin_put(&path, json!({"name": "Renamed", "kind": "openai", "base_url": mock.url("/v1")})).await;
    assert_eq!(status, StatusCode::OK, "{updated}");
    assert_eq!(updated["api_key_hint"], "sk-…3a6f");
    let response = gateway.chat(&key, user("hi")).await;
    assert_eq!(response.headers()["x-aidigest-provider"], "Renamed", "the rename is live");
    assert_eq!(mock.last().bearer(), Some(secret));

    // ...and entering one replaces it, effective immediately.
    let rotated = "sk-rotated-00000000beef";
    let (status, updated) = gateway
        .admin_put(&path, json!({"name": "Renamed", "kind": "openai", "base_url": mock.url("/v1"), "api_key": rotated}))
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(updated["api_key_hint"], "sk-…beef");
    gateway.chat(&key, user("hi")).await;
    assert_eq!(mock.last().bearer(), Some(rotated));

    // A stored key cannot be redirected to another host, another path of the
    // same host (it may belong to someone else), or another vendor.
    let elsewhere = Mock::text("collected").await;
    for moved in [
        json!({"name": "Renamed", "kind": "openai", "base_url": elsewhere.url("/v1")}),
        json!({"name": "Renamed", "kind": "openai", "base_url": mock.url("/other-tenant/v1")}),
        json!({"name": "Renamed", "kind": "openrouter", "base_url": mock.url("/v1")}),
    ] {
        let (status, body) = gateway.admin_put(&path, moved).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(body["error"]["code"], "validation_failed");
        assert!(body["error"]["fields"]["api_key"].as_str().unwrap().contains("entered again"));
    }
    assert_eq!(gateway.admin_get(&path).await["base_url"], mock.url("/v1"));
    assert_eq!(elsewhere.hits(), 0);

    // Names are unique, whatever their case.
    let duplicate = json!({"name": "RENAMED", "kind": "openai", "api_key": "sk-another-key-000000"});
    let (status, body) = gateway.admin_post("/providers", duplicate).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"]["code"], "name_taken");
    assert!(body["error"]["fields"]["name"].is_string());

    // Every problem with a form is reported at once.
    let (status, body) =
        gateway.admin_post("/providers", json!({"name": " ", "kind": "telepathy", "base_url": "ftp://x"})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let fields: Vec<&String> = body["error"]["fields"].as_object().unwrap().keys().collect();
    assert_eq!(fields, ["api_key", "base_url", "kind", "name"]);

    // A provider a channel still routes to cannot be deleted from under it.
    let (status, body) = gateway.admin_delete(&path).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"]["code"], "provider_in_use");
    assert_eq!(gateway.admin_delete(&format!("/channels/{channel_id}")).await.0, StatusCode::NO_CONTENT);
    assert_eq!(gateway.admin_delete(&path).await.0, StatusCode::NO_CONTENT);
    assert_eq!(gateway.admin_delete(&path).await.0, StatusCode::NOT_FOUND);
    assert_eq!(gateway.admin_delete("/providers/not-an-id").await.0, StatusCode::NOT_FOUND);
    assert_eq!(gateway.admin_get("/providers").await["data"], json!([]));
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_connection_test_reports_what_the_provider_said(pool: PgPool) {
    let models = json!({"object": "list", "data": [{"id": "m-small"}, {"id": "m-large"}, {"id": "m-mini"}]});
    let mock = Mock::start(vec![
        Reply::json(models.clone()),
        Reply::error(401, "Incorrect API key provided"),
        Reply::json(models),
    ])
    .await;
    let gateway = TestGateway::start(pool).await;

    // A form that has not been saved yet.
    let form = json!({"kind": "openai", "base_url": mock.url("/v1"), "api_key": "sk-typed-into-the-form"});
    let (status, result) = gateway.admin_post("/providers/test", form.clone()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(result["ok"], true);
    assert_eq!(result["status"], 200);
    assert_eq!(result["models"], 3);
    assert_eq!(result["message"], "Connected. 3 models available.");
    assert!(result["latency_ms"].is_u64());
    let probe = mock.last();
    assert_eq!((probe.method.as_str(), probe.path.as_str()), ("GET", "/v1/models"));
    assert_eq!(probe.bearer(), Some("sk-typed-into-the-form"));
    assert_eq!(gateway.admin_get("/providers").await["data"], json!([]), "testing saves nothing");

    // A rejected credential is a result, not an error of this API.
    let (status, result) = gateway.admin_post("/providers/test", form).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(result["ok"], false);
    assert_eq!(result["status"], 401);
    assert_eq!(result["message"], "HTTP 401: Incorrect API key provided");
    assert!(result.get("models").is_none());

    // A saved provider is tested with its stored key, and the result is kept.
    let id = gateway.provider("primary", "openai", &mock.url("/v1")).await;
    let (_, result) = gateway.admin_post("/providers/test", json!({"id": id})).await;
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(mock.last().bearer(), Some("sk-primary-secret"));
    let saved = gateway.admin_get(&format!("/providers/{id}")).await;
    assert_eq!(saved["last_test"]["ok"], true);
    assert_eq!(saved["last_test"]["message"], "Connected. 3 models available.");
    assert!(saved["last_test"]["at"].is_string() && saved["last_test"]["latency_ms"].is_i64());

    // The stored key is not released to a host it was not saved for...
    let elsewhere = Mock::text("collected").await;
    let (status, body) =
        gateway.admin_post("/providers/test", json!({"id": id, "base_url": elsewhere.url("/v1")})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(body["error"]["fields"]["api_key"].as_str().unwrap().contains("entered again"));
    assert_eq!(elsewhere.hits(), 0);
    // ...nor to another path of its own host, which may be another tenant's...
    let before = mock.hits();
    let (status, body) =
        gateway.admin_post("/providers/test", json!({"id": id, "base_url": mock.url("/other-tenant/v1")})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(body["error"]["fields"]["api_key"].as_str().unwrap().contains("entered again"));
    assert_eq!(mock.hits(), before);
    // ...though the operator may of course type one in for that host.
    let other = json!({"id": id, "base_url": elsewhere.url("/v1"), "api_key": "sk-for-the-other-host"});
    let (_, result) = gateway.admin_post("/providers/test", other).await;
    assert_eq!(result["ok"], true);
    assert_eq!(result["message"], "Connected. The credential was accepted.", "this reply was not a model list");
    assert_eq!(elsewhere.last().bearer(), Some("sk-for-the-other-host"));
    assert_eq!(
        gateway.admin_get(&format!("/providers/{id}")).await["last_test"],
        saved["last_test"],
        "testing something else does not overwrite the saved provider's result"
    );

    // The model picker uses the same stored credential.
    let listed = gateway.admin_get(&format!("/providers/{id}/models")).await;
    assert_eq!(listed["data"], json!(["m-large", "m-mini", "m-small"]));

    // A host that is not there.
    let unreachable = json!({"kind": "custom", "base_url": dead_url().await, "api_key": "k"});
    let (status, result) = gateway.admin_post("/providers/test", unreachable).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(result["ok"], false);
    assert_eq!(result["status"], Value::Null);
    assert!(result["message"].as_str().unwrap().starts_with("Could not connect"), "{result}");

    // Incomplete forms are refused before anything is sent.
    for (form, field) in [
        (json!({}), "kind"),
        (json!({"kind": "custom", "api_key": "k"}), "base_url"),
        (json!({"kind": "openai"}), "api_key"),
        (json!({"kind": "openai", "base_url": "not a url", "api_key": "k"}), "base_url"),
    ] {
        let (status, body) = gateway.admin_post("/providers/test", form.clone()).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{form}");
        assert!(body["error"]["fields"][field].is_string(), "{form} -> {body}");
    }
    let (status, _) = gateway.admin_post("/providers/test", json!({"id": Uuid::now_v7()})).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

// ---------------------------------------------------------------------------
// Channels
// ---------------------------------------------------------------------------

#[sqlx::test(migrations = "../../migrations")]
async fn a_channel_key_is_shown_once_and_stored_as_a_hash(pool: PgPool) {
    let mock = Mock::text("ok").await;
    let gateway = TestGateway::start(pool.clone()).await;
    let provider = gateway.provider("primary", "openai", &mock.url("/v1")).await;

    let new = json!({
        "name": "Support",
        "description": "  Tier-one help desk  ",
        "system_prompt": "Be kind.\n",
        "routes": [{"provider_id": provider, "model": "m"}, {"provider_id": provider}],
    });
    let (status, created) = gateway.admin_post("/channels", new).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let id = created["id"].as_str().unwrap().to_owned();
    let key = created["api_key"].as_str().unwrap().to_owned();

    assert!(key.starts_with("aid_") && key.len() == 44, "{key}");
    assert_eq!(created["key_prefix"].as_str().unwrap(), &key[..12]);
    assert_eq!(created["description"], "Tier-one help desk");
    assert_eq!(created["system_prompt"], "Be kind.\n", "a prompt is stored exactly as written");
    // Defaults.
    assert_eq!(created["injection_mode"], "prepend");
    assert_eq!(created["routing_mode"], "sequential");
    assert_eq!(created["timeout_ms"], 120_000);
    assert_eq!(created["enabled"], true);
    let routes = created["routes"].as_array().unwrap();
    assert_eq!(routes.len(), 2);
    assert_eq!(routes[0]["provider_name"], "primary");
    assert_eq!(routes[0]["provider_kind"], "openai");
    assert_eq!(
        (&routes[0]["model"], &routes[0]["priority"], &routes[0]["weight"]),
        (&json!("m"), &json!(0), &json!(0))
    );
    assert_eq!((&routes[1]["model"], &routes[1]["priority"]), (&json!(""), &json!(1)));
    assert_eq!(routes[0]["active"], true);
    assert_eq!(routes[0]["health"]["state"], "closed");

    // Afterwards only the prefix is ever shown.
    let fetched = gateway.admin_get(&format!("/channels/{id}")).await;
    let listed = gateway.admin_get("/channels").await;
    assert_eq!(listed["data"][0], fetched);
    for body in [&fetched, &listed] {
        assert!(body.get("api_key").is_none());
        assert!(!body.to_string().contains(&key[12..]));
    }

    // The database holds a SHA-256 digest and the prefix; the key is nowhere.
    let (hash, prefix, row): (Vec<u8>, String, String) =
        sqlx::query_as("SELECT key_hash, key_prefix, row_to_json(c)::text FROM channels c")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(hash, gateway_core::crypto::hash_api_key(&key));
    assert_eq!(prefix, &key[..12]);
    assert!(!row.contains(&key[12..]));

    // Deleting the channel revokes the key and removes its routes.
    assert_eq!(gateway.chat(&key, user("hi")).await.status(), StatusCode::OK);
    assert_eq!(gateway.admin_delete(&format!("/channels/{id}")).await.0, StatusCode::NO_CONTENT);
    assert_eq!(gateway.chat(&key, user("hi")).await.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(gateway.admin_get(&format!("/providers/{provider}")).await["route_count"], 0);
    assert_eq!(gateway.admin_delete(&format!("/channels/{id}")).await.0, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "../../migrations")]
async fn channel_input_is_validated_field_by_field(pool: PgPool) {
    let gateway = TestGateway::start(pool).await;
    let provider = gateway.provider("primary", "openai", "https://api.example.test/v1").await;
    let route = json!({"provider_id": provider, "model": "m"});
    let (id, _) = gateway.channel(json!({"name": "Taken", "routes": [route]})).await;

    let fields_of = |body: &Value| -> Vec<String> {
        body["error"]["fields"].as_object().map(|fields| fields.keys().cloned().collect()).unwrap_or_default()
    };

    let bad = json!({"name": "", "injection_mode": "replace", "routing_mode": "fastest", "timeout_ms": 5});
    let (status, body) = gateway.admin_post("/channels", bad).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["error"]["code"], "validation_failed");
    assert_eq!(fields_of(&body), ["injection_mode", "name", "routing_mode", "timeout_ms"]);

    let cases = [
        // A route to a provider that does not exist.
        json!({"name": "x", "routes": [{"provider_id": Uuid::now_v7(), "model": "m"}]}),
        // The same provider and model twice.
        json!({"name": "x", "routes": [route, route]}),
        // A share of traffic above 100%.
        json!({"name": "x", "routing_mode": "weighted", "routes": [{"provider_id": provider, "weight": 101}]}),
        // Weighted routing with nothing to weigh.
        json!({"name": "x", "routing_mode": "weighted", "routes": [route]}),
    ];
    for case in cases {
        let (status, body) = gateway.admin_post("/channels", case.clone()).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{case}");
        assert_eq!(fields_of(&body), ["routes"], "{case} -> {body}");
    }

    let (status, body) = gateway.admin_post("/channels", json!({"name": "taken"})).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"]["code"], "name_taken");
    assert_eq!(fields_of(&body), ["name"]);

    // Updates are validated the same way and leave the channel alone when refused.
    let (status, _) = gateway.admin_put(&format!("/channels/{id}"), json!({"name": "Taken", "timeout_ms": 1})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let unchanged = gateway.admin_get(&format!("/channels/{id}")).await;
    assert_eq!(unchanged["timeout_ms"], 120_000);
    assert_eq!(unchanged["routes"].as_array().unwrap().len(), 1);

    let (status, _) = gateway.admin_put(&format!("/channels/{}", Uuid::now_v7()), json!({"name": "ghost"})).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = gateway.admin_put("/channels/not-an-id", json!({"name": "ghost"})).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Bodies that are not JSON get the API's own error envelope, not a stack trace.
    let not_json = gateway
        .admin(Method::POST, "/channels")
        .header("content-type", "application/json")
        .body("{\"name\": ")
        .send()
        .await
        .unwrap();
    let (status, body) = json_of(not_json).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], "invalid_json");
    let no_type = gateway.admin(Method::POST, "/channels").body("{\"name\": \"x\"}").send().await.unwrap();
    let (status, body) = json_of(no_type).await;
    assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert_eq!(body["error"]["code"], "unsupported_media_type");

    assert_eq!(gateway.admin_get("/channels").await["data"].as_array().unwrap().len(), 1, "nothing slipped through");
}

// ---------------------------------------------------------------------------
// Audit log and statistics
// ---------------------------------------------------------------------------

struct Traffic {
    alpha: String,
    good_provider: String,
    /// Request ids, oldest first.
    ids: Vec<String>,
}

/// Five requests of every kind the audit log distinguishes:
/// two plain successes, a failover, a failure, and a playground call.
async fn traffic(gateway: &TestGateway, good: &Mock, bad: &Mock) -> Traffic {
    let a = gateway.provider("a", "openai", &good.url("/v1")).await;
    let b = gateway.provider("b", "openai", &bad.url("/v1")).await;
    let route = |provider: &str| json!({"provider_id": provider, "model": "m"});
    let (alpha, alpha_key) = gateway.channel(json!({"name": "alpha", "routes": [route(&a)]})).await;
    let (_, beta_key) = gateway.channel(json!({"name": "beta", "routes": [route(&b), route(&a)]})).await;
    let (_, gamma_key) = gateway.channel(json!({"name": "gamma", "routes": [route(&b)]})).await;

    let mut ids = Vec::new();
    for (key, text) in [
        (&alpha_key, "How do I reset my password?"),
        (&alpha_key, "What is the refund policy?"),
        (&beta_key, "Translate 100% of this"),
        (&gamma_key, "This one cannot be served"),
    ] {
        let response = gateway.chat(key, user(text)).await;
        ids.push(response.headers()["x-request-id"].to_str().unwrap().to_owned());
    }
    let playground = gateway
        .admin(Method::POST, &format!("/playground/{alpha}/chat/completions"))
        .json(&user("Trying the playground"))
        .send()
        .await
        .unwrap();
    assert_eq!(playground.status(), StatusCode::OK);
    ids.push(playground.headers()["x-request-id"].to_str().unwrap().to_owned());

    gateway.logs(5).await;
    Traffic { alpha, good_provider: a, ids }
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_audit_log_can_be_searched_filtered_and_paged(pool: PgPool) {
    let good = Mock::text("Certainly.").await;
    let bad = Mock::start(vec![Reply::error(500, "boom")]).await;
    let gateway = TestGateway::start(pool).await;
    let Traffic { alpha, good_provider, ids } = traffic(&gateway, &good, &bad).await;

    let search = async |query: &[(&str, &str)]| -> Value {
        let response = gateway.admin(Method::GET, "/logs").query(query).send().await.unwrap();
        assert_eq!(response.status(), StatusCode::OK, "{query:?}");
        response.json().await.unwrap()
    };
    let found = |page: &Value| -> Vec<String> {
        page["data"].as_array().unwrap().iter().map(|row| row["id"].as_str().unwrap().to_owned()).collect()
    };
    let newest_first: Vec<String> = ids.iter().rev().cloned().collect();

    let all = search(&[]).await;
    assert_eq!(found(&all), newest_first);
    assert_eq!(
        (&all["total"], &all["total_capped"], &all["limit"], &all["offset"]),
        (&json!(5), &json!(false), &json!(50), &json!(0))
    );
    let row = &all["data"][0];
    assert_eq!(row["request_preview"], "Trying the playground");
    assert_eq!(row["response_preview"], "Certainly.");
    assert!(row.get("request_body").is_none(), "list rows leave the payloads out");

    // Paging walks the whole set without overlap.
    let mut paged = Vec::new();
    for offset in ["0", "2", "4"] {
        let page = search(&[("limit", "2"), ("offset", offset)]).await;
        assert_eq!(page["total"], 5);
        paged.extend(found(&page));
    }
    assert_eq!(paged, newest_first);
    assert_eq!(search(&[("limit", "0")]).await["limit"], 1);
    assert_eq!(search(&[("limit", "100000")]).await["limit"], 200);

    // Filters.
    assert_eq!(found(&search(&[("outcome", "error")]).await), [ids[3].clone()]);
    assert_eq!(found(&search(&[("outcome", "failover")]).await), [ids[2].clone()]);
    assert_eq!(search(&[("outcome", "ok")]).await["total"], 4);
    assert_eq!(search(&[("outcome", "cancelled")]).await["total"], 0);
    assert_eq!(found(&search(&[("source", "playground")]).await), [ids[4].clone()]);
    assert_eq!(search(&[("source", "api")]).await["total"], 4);
    assert_eq!(found(&search(&[("channel_id", &alpha)]).await), [ids[4].clone(), ids[1].clone(), ids[0].clone()]);
    assert_eq!(search(&[("provider_id", &good_provider)]).await["total"], 4);
    assert_eq!(found(&search(&[("channel_id", &alpha), ("source", "api"), ("limit", "1")]).await), [ids[1].clone()]);
    assert_eq!(search(&[("from", "2000-01-01T00:00:00Z"), ("to", "2999-01-01T00:00:00Z")]).await["total"], 5);
    assert_eq!(search(&[("from", "2999-01-01T00:00:00Z")]).await["total"], 0);
    assert_eq!(search(&[("to", "2000-01-01T00:00:00Z")]).await["total"], 0);

    // Free text: previews, error messages and names, case-insensitively.
    assert_eq!(found(&search(&[("q", "REFUND")]).await), [ids[1].clone()]);
    assert_eq!(found(&search(&[("q", "boom")]).await), [ids[3].clone()], "matched in the error message");
    assert_eq!(found(&search(&[("q", "gamma")]).await), [ids[3].clone()]);
    assert_eq!(search(&[("q", "certainly")]).await["total"], 4);
    // Wildcards in the search box are ordinary characters.
    assert_eq!(found(&search(&[("q", "%")]).await), [ids[2].clone()]);
    assert_eq!(search(&[("q", "_")]).await["total"], 0);
    // A pasted request id finds exactly that request.
    assert_eq!(found(&search(&[("q", &ids[0])]).await), [ids[0].clone()]);

    // Nonsense filters are refused rather than ignored.
    for (query, status) in [
        (("outcome", "bogus"), StatusCode::UNPROCESSABLE_ENTITY),
        (("source", "web"), StatusCode::UNPROCESSABLE_ENTITY),
        (("channel_id", "not-an-id"), StatusCode::BAD_REQUEST),
        (("from", "yesterday"), StatusCode::BAD_REQUEST),
    ] {
        let response = gateway.admin(Method::GET, "/logs").query(&[query]).send().await.unwrap();
        assert_eq!(response.status(), status, "{query:?}");
    }

    // The inspector's view of one request.
    let failover = gateway.admin_get(&format!("/logs/{}", ids[2])).await;
    assert_eq!(failover["channel_name"], "beta");
    assert_eq!(failover["attempt_count"], 2);
    assert_eq!(failover["attempts"][0]["status"], 500);
    assert_eq!(failover["request_body"]["messages"][0]["content"], "Translate 100% of this");
    assert_eq!(failover["response_body"]["choices"][0]["message"]["content"], "Certainly.");
    assert_eq!(failover["client_ip"], "127.0.0.1");
    let missing = gateway.admin(Method::GET, &format!("/logs/{}", Uuid::now_v7())).send().await.unwrap();
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "../../migrations")]
async fn oversized_payloads_are_logged_as_a_bounded_envelope(pool: PgPool) {
    let mock = Mock::text("ok").await;
    let gateway = TestGateway::start_with(pool, &[("LOG_MAX_BODY_BYTES", "2048")]).await;
    let key = gateway.simple_channel(&mock).await;

    let big = "x".repeat(20_000);
    assert_eq!(gateway.chat(&key, user(&big)).await.status(), StatusCode::OK);
    assert_eq!(mock.last().body["messages"][0]["content"], big.as_str(), "the provider still gets all of it");

    let log = gateway.last_log(1).await;
    assert_eq!(log["request_body"]["_truncated"], true);
    assert!(log["request_body"]["_bytes"].as_u64().unwrap() > 20_000);
    assert_eq!(log["request_body"]["_preview"].as_str().unwrap().len(), 4096);
    assert_eq!(log["upstream_body"]["_truncated"], true);
    assert_eq!(log["response_body"]["choices"][0]["message"]["content"], "ok", "small bodies are kept whole");
    assert_eq!(log["request_preview"].as_str().unwrap().chars().count(), 301, "300 characters and an ellipsis");
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_overview_aggregates_what_was_logged(pool: PgPool) {
    let good = Mock::text("Certainly.").await;
    let bad = Mock::start(vec![Reply::error(500, "boom")]).await;
    let gateway = TestGateway::start(pool).await;
    let Traffic { ids, .. } = traffic(&gateway, &good, &bad).await;

    let overview = gateway.admin_get("/stats/overview?window=1h").await;
    assert_eq!(overview["window"], "1h");
    assert_eq!(overview["bucket_seconds"], 60);

    let totals = &overview["totals"];
    assert_eq!(totals["requests"], 5);
    assert_eq!(totals["errors"], 1);
    assert_eq!(totals["failovers"], 1);
    assert_eq!(totals["cancelled"], 0);
    assert_eq!(totals["streams"], 0);
    assert_eq!((&totals["prompt_tokens"], &totals["completion_tokens"]), (&json!(44), &json!(28)));
    assert!(totals["p50_latency_ms"].is_number() && totals["p95_latency_ms"].is_number());
    assert!(totals["avg_overhead_us"].is_number());
    assert_eq!(totals["p50_ttft_ms"], Value::Null, "nothing was streamed");

    // One point per minute across the hour, quiet minutes included.
    let series = overview["series"].as_array().unwrap();
    assert!((60..=61).contains(&series.len()), "{} points", series.len());
    assert_eq!(series.iter().map(|point| point["requests"].as_i64().unwrap()).sum::<i64>(), 5);
    assert_eq!(series.iter().map(|point| point["errors"].as_i64().unwrap()).sum::<i64>(), 1);
    assert_eq!(series.iter().map(|point| point["tokens"].as_i64().unwrap()).sum::<i64>(), 72);
    assert_eq!(series[0]["p50_latency_ms"], Value::Null, "a minute without traffic has no latency");

    // Traffic by the provider that produced the outcome.
    let providers = overview["providers"].as_array().unwrap();
    assert_eq!(providers.len(), 2);
    assert_eq!(
        (&providers[0]["provider_name"], &providers[0]["requests"], &providers[0]["errors"]),
        (&json!("a"), &json!(4), &json!(0))
    );
    assert_eq!(providers[0]["provider_kind"], "openai");
    assert_eq!(
        (&providers[1]["provider_name"], &providers[1]["requests"], &providers[1]["errors"]),
        (&Value::Null, &json!(1), &json!(1))
    );

    let channels: Vec<(&str, i64, i64)> = overview["channels"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| (c["channel_name"].as_str().unwrap(), c["requests"].as_i64().unwrap(), c["errors"].as_i64().unwrap()))
        .collect();
    assert_eq!(channels, [("alpha", 3, 0), ("beta", 1, 0), ("gamma", 1, 1)]);

    // Alerts: what failed, and what only succeeded thanks to a failover.
    let alerts = overview["alerts"].as_array().unwrap();
    assert_eq!(alerts.len(), 2);
    assert_eq!(alerts[0]["id"], ids[3].as_str());
    assert_eq!((&alerts[0]["status_code"], &alerts[0]["error_kind"]), (&json!(502), &json!("all_providers_failed")));
    assert!(alerts[0]["error_message"].as_str().unwrap().contains("boom"));
    assert_eq!(alerts[1]["id"], ids[2].as_str());
    assert_eq!((&alerts[1]["status_code"], &alerts[1]["attempt_count"]), (&json!(200), &json!(2)));

    // The live numbers come from memory and agree.
    let live = &overview["live"];
    assert_eq!((&live["requests_1m"], &live["errors_1m"], &live["failovers_1m"]), (&json!(5), &json!(1), &json!(1)));
    assert_eq!(live["tokens_1m"], 72);
    assert_eq!((&live["logs_written"], &live["logs_dropped"], &live["logs_failed"]), (&json!(5), &json!(0), &json!(0)));
    assert_eq!(live["in_flight"], 0);
    assert_eq!(live["providers"][0], json!({"provider": "a", "requests": 4, "errors": 0}));
    assert_eq!(live["series"].as_array().unwrap().len(), 60);

    // Other windows use coarser buckets.
    let day = gateway.admin_get("/stats/overview").await;
    assert_eq!((&day["window"], &day["bucket_seconds"]), (&json!("24h"), &json!(900)));
    assert_eq!(day["totals"]["requests"], 5);
    let week = gateway.admin_get("/stats/overview?window=7d").await;
    assert_eq!(week["bucket_seconds"], 7200);
    assert!((84..=85).contains(&week["series"].as_array().unwrap().len()));
    let bogus = gateway.admin(Method::GET, "/stats/overview?window=1y").send().await.unwrap();
    assert_eq!(bogus.status(), StatusCode::BAD_REQUEST);
}

// ---------------------------------------------------------------------------
// Live feed
// ---------------------------------------------------------------------------

/// Reads from an event stream until an event named `name` has fully arrived,
/// and returns its data. Earlier events are discarded.
async fn next_event(feed: &mut reqwest::Response, buffer: &mut String, name: &str) -> Value {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        while let Some((event, rest)) = buffer.split_once("\n\n") {
            let (event, rest) = (event.to_owned(), rest.to_owned());
            *buffer = rest;
            let field = |prefix: &str| event.lines().find_map(|line| line.strip_prefix(prefix)).map(str::to_owned);
            if field("event: ").as_deref() == Some(name) {
                return serde_json::from_str(&field("data: ").expect("event data")).expect("event JSON");
            }
        }
        let chunk = tokio::time::timeout_at(deadline, feed.chunk())
            .await
            .unwrap_or_else(|_| panic!("no `{name}` event within 5 s"))
            .expect("event stream read")
            .expect("the event stream ended early");
        buffer.push_str(std::str::from_utf8(&chunk).expect("UTF-8"));
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_live_feed_pushes_metrics_and_every_finished_request(pool: PgPool) {
    let mock = Mock::text("ok").await;
    let gateway = TestGateway::start(pool).await;
    let key = gateway.simple_channel(&mock).await;

    let mut feed = gateway.admin(Method::GET, "/events").send().await.unwrap();
    assert_eq!(feed.status(), StatusCode::OK);
    assert_eq!(feed.headers()["content-type"], "text/event-stream");
    let mut buffer = String::new();

    // A snapshot arrives immediately, so the dashboard never starts blank.
    let first = next_event(&mut feed, &mut buffer, "metrics").await;
    assert_eq!(first["requests_1m"], 0);
    assert_eq!(first["log_queue_capacity"], 8192);
    assert!(first["config_generation"].as_u64().unwrap() >= 1);

    let response = gateway.chat(&key, user("hi")).await;
    let request_id = response.headers()["x-request-id"].to_str().unwrap().to_owned();

    let request = next_event(&mut feed, &mut buffer, "request").await;
    assert_eq!(request["id"], request_id.as_str());
    assert_eq!(request["source"], "api");
    assert_eq!(request["channel_name"], "default");
    assert_eq!(request["provider_name"], "primary");
    assert_eq!(request["model"], "mock-model");
    assert_eq!(request["status_code"], 200);
    assert_eq!(request["total_tokens"], 18);
    assert_eq!(request["attempt_count"], 1);

    // Snapshots keep coming, and the next one counts the request.
    let later = next_event(&mut feed, &mut buffer, "metrics").await;
    assert_eq!(later["requests_1m"], 1);
    assert_eq!(later["providers"][0]["provider"], "primary");

    // A feed that never ended would hold a graceful shutdown open.
    gateway.state.draining.cancel();
    let ended =
        tokio::time::timeout(Duration::from_secs(3), async { while let Ok(Some(_)) = feed.chunk().await {} }).await;
    assert!(ended.is_ok(), "the event stream did not end when the gateway started draining");
}

// ---------------------------------------------------------------------------
// Playground
// ---------------------------------------------------------------------------

#[sqlx::test(migrations = "../../migrations")]
async fn the_playground_runs_the_real_pipeline_without_a_channel_key(pool: PgPool) {
    let mock = Mock::start(vec![Reply::Text("ok"), Reply::stream(&["stream", "ed"])]).await;
    let gateway = TestGateway::start(pool).await;
    let provider = gateway.provider("primary", "openai", &mock.url("/v1")).await;
    // Not yet enabled: the operator wants to try it before clients can.
    let (id, key) = gateway
        .channel(json!({
            "name": "staging",
            "enabled": false,
            "system_prompt": "Always answer in haiku.",
            "routes": [{"provider_id": provider, "model": "m"}],
        }))
        .await;
    let path = format!("/playground/{id}/chat/completions");
    assert_eq!(gateway.chat(&key, user("hi")).await.status(), StatusCode::FORBIDDEN);

    let response = gateway.admin(Method::POST, &path).json(&user("hi")).send().await.unwrap();
    assert_eq!(response.headers()["x-aidigest-provider"], "primary");
    let (status, body) = json_of(response).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["choices"][0]["message"]["content"], "ok");
    assert_eq!(mock.last().body["messages"][0], json!({"role": "system", "content": "Always answer in haiku."}));

    let mut streaming = user("hi");
    streaming["stream"] = json!(true);
    let response = gateway.admin(Method::POST, &path).json(&streaming).send().await.unwrap();
    assert_eq!(response.headers()["content-type"], "text/event-stream");
    let events = sse_data(&response.text().await.unwrap());
    assert_eq!(crate::common::stream_text(&events), "streamed");
    assert_eq!(events.last().map(String::as_str), Some("[DONE]"));

    // The refusal of the channel key comes first: it is on the channel's
    // record too. The playground's two requests follow it.
    let logs = gateway.logs(3).await;
    assert_eq!(logs.len(), 3);
    assert_eq!((&logs[0]["source"], &logs[0]["status_code"]), (&json!("api"), &json!(403)));
    assert_eq!(logs[0]["error_kind"], "channel_disabled");
    let playground = &logs[1..];
    assert!(playground.iter().all(|log| log["source"] == "playground" && log["channel_name"] == "staging"));
    assert_eq!(playground[0]["injected_prompt"], "Always answer in haiku.");
    assert_eq!((&playground[0]["stream"], &playground[1]["stream"]), (&json!(false), &json!(true)));

    // It is an admin endpoint: the channel's own key does not open it.
    let with_channel_key =
        gateway.http.post(gateway.url(&format!("/api/admin{path}"))).header("x-api-key", &key).json(&user("hi")).send();
    assert_eq!(with_channel_key.await.unwrap().status(), StatusCode::UNAUTHORIZED);
    let unknown = format!("/playground/{}/chat/completions", Uuid::now_v7());
    assert_eq!(gateway.admin_post(&unknown, user("hi")).await.0, StatusCode::NOT_FOUND);
    assert_eq!(mock.hits(), 2);
}

// ---------------------------------------------------------------------------
// Everything else on the port
// ---------------------------------------------------------------------------

#[sqlx::test(migrations = "../../migrations")]
async fn the_dashboard_health_checks_and_metadata_are_served(pool: PgPool) {
    let gateway = TestGateway::start(pool).await;
    let get = |path: &str| gateway.http.get(gateway.url(path)).send();

    // The dashboard, or — in a build without it — a page saying so. Either
    // way it is a locked-down HTML document.
    for path in ["/", "/channels", "/logs/0198c0de-0000-7000-8000-000000000000"] {
        let page = get(path).await.unwrap();
        assert_eq!(page.status(), StatusCode::OK, "{path}");
        let headers = page.headers();
        assert!(headers["content-type"].to_str().unwrap().starts_with("text/html"), "{path}");
        let policy = headers["content-security-policy"].to_str().unwrap();
        assert!(policy.contains("default-src 'self'") && policy.contains("frame-ancestors 'none'"));
        assert!(!policy.contains("script-src 'self' 'unsafe-inline'"), "no inline scripts");
        assert_eq!(headers["x-frame-options"], "DENY");
        assert_eq!(headers["x-content-type-options"], "nosniff");
        assert_eq!(headers["referrer-policy"], "no-referrer");
        assert!(page.text().await.unwrap().to_lowercase().contains("<!doctype html>"));
    }
    assert_eq!(get("/assets/missing-0000.js").await.unwrap().status(), StatusCode::NOT_FOUND);
    assert_eq!(gateway.http.post(gateway.url("/")).send().await.unwrap().status(), StatusCode::METHOD_NOT_ALLOWED);

    // Mistyped API paths answer as an API, not with a web page.
    for path in ["/api/nope", "/v1/nope", "/v1"] {
        let (status, body) = json_of(get(path).await.unwrap()).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
        assert_eq!(body["error"]["code"], "not_found", "{path}");
    }
    let (status, body) = json_of(gateway.admin(Method::GET, "/nope").send().await.unwrap()).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["error"]["type"], "not_found_error");

    let (status, body) = json_of(get("/healthz").await.unwrap()).await;
    assert_eq!((status, body), (StatusCode::OK, json!({"status": "ok"})));
    let (status, body) = json_of(get("/readyz").await.unwrap()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!((&body["status"], &body["database"]), (&json!("ready"), &json!(true)));

    let meta = gateway.admin_get("/meta").await;
    assert_eq!(meta["version"], env!("CARGO_PKG_VERSION"));
    let kinds: Vec<&str> =
        meta["provider_kinds"].as_array().unwrap().iter().map(|k| k["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["openai", "gemini", "anthropic", "openrouter", "omnirouter", "custom"]);
    assert_eq!(meta["provider_kinds"][2]["default_base_url"], "https://api.anthropic.com/v1");
    assert_eq!(meta["provider_kinds"][5]["default_base_url"], Value::Null);
    assert_eq!(meta["injection_modes"], json!(["prepend", "override", "append"]));
    assert_eq!(meta["routing_modes"], json!(["sequential", "round_robin", "weighted"]));
    assert_eq!(meta["channel_key_prefix"], "aid_");
    assert_eq!(meta["limits"]["timeout_ms"], json!({"min": 1000, "max": 900_000, "default": 120_000}));
    assert_eq!(meta["log_retention_days"], 30);
}
