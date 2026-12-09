//! The provider vault: upstream credentials, stored sealed.
//!
//! The vault is write-only. A key goes in through `create` or `update` and is
//! never sent back; what the API returns is a masked hint. Two rules keep that
//! true in practice:
//!
//! * A stored key is only ever used against the destination it was saved for.
//!   Changing a provider's kind or its base URL requires the key to be entered
//!   again, and so does testing a destination that differs from the saved
//!   one. Otherwise anyone at an unlocked dashboard could point a provider at
//!   a server of their own and collect the key from its logs. The whole
//!   address counts, not only the host: a vendor-fronting gateway or a shared
//!   proxy serves other tenants under other paths of the same host.
//! * Each ciphertext is bound to its provider's id, so it cannot be moved to
//!   another row.

use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::State;
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use chrono::{DateTime, Utc};
use gateway_core::adapter::{UpstreamRequest, adapter_for, truncate};
use gateway_core::crypto::mask_secret;
use gateway_core::{ProviderAdapter, ProviderKind, ProviderTarget, Secret};
use http::{HeaderValue, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::json;
use url::Url;
use uuid::Uuid;

use super::extract::{ApiJson, ApiPath};
use crate::db::providers::{self, NewProvider, ProviderRow, ProviderUpdate};
use crate::db::{is_foreign_key_violation, is_unique_violation};
use crate::error::{ApiError, ApiResult, Validation};
use crate::proxy::upstream::{self, describe};
use crate::state::AppState;

const MAX_NAME_CHARS: usize = 100;
const MAX_KEY_BYTES: usize = 8 * 1024;
const TEST_TIMEOUT: Duration = Duration::from_secs(15);
/// Model lists run to a megabyte or so on the larger aggregators.
const MAX_PROBE_BYTES: usize = 8 * 1024 * 1024;
const MAX_TEST_MESSAGE_CHARS: usize = 500;

// ---------------------------------------------------------------------------
// Representation
// ---------------------------------------------------------------------------

#[derive(Serialize)]
pub struct ProviderView {
    id: Uuid,
    name: String,
    kind: String,
    kind_label: &'static str,
    /// The operator's override, if any.
    base_url: Option<String>,
    /// Where requests actually go.
    effective_base_url: Option<String>,
    /// e.g. `sk-…9f2c`. The key itself is never returned.
    api_key_hint: String,
    /// Whether the stored key can be decrypted with the current `MASTER_KEY`.
    key_ok: bool,
    enabled: bool,
    /// Channel routes that use this provider.
    route_count: i64,
    last_test: Option<LastTest>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

#[derive(Serialize)]
struct LastTest {
    at: DateTime<Utc>,
    ok: bool,
    latency_ms: Option<i32>,
    message: Option<String>,
}

fn view(state: &AppState, row: ProviderRow) -> ProviderView {
    let kind = row.kind.parse::<ProviderKind>().ok();
    ProviderView {
        key_ok: state.vault.open(&row.api_key_enc, row.id.as_bytes()).is_ok(),
        effective_base_url: kind.and_then(|kind| kind.resolve_base_url(row.base_url.as_deref())),
        kind_label: kind.map_or("Unknown", ProviderKind::label),
        last_test: row.last_test_at.map(|at| LastTest {
            at,
            ok: row.last_test_ok.unwrap_or(false),
            latency_ms: row.last_test_latency_ms,
            message: row.last_test_message,
        }),
        id: row.id,
        name: row.name,
        kind: row.kind,
        base_url: row.base_url,
        api_key_hint: row.api_key_hint,
        enabled: row.enabled,
        route_count: row.route_count,
        created_at: row.created_at,
        updated_at: row.updated_at,
    }
}

// ---------------------------------------------------------------------------
// Input
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub struct ProviderInput {
    #[serde(default)]
    name: String,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    base_url: Option<String>,
    /// Required when creating. When updating, omit it (or send it empty) to
    /// keep the stored key.
    #[serde(default)]
    api_key: Option<String>,
    #[serde(default = "yes")]
    enabled: bool,
}

fn yes() -> bool {
    true
}

struct ValidProvider {
    name: String,
    kind: ProviderKind,
    base_url: Option<String>,
    api_key: Option<String>,
    enabled: bool,
}

/// Normalises a base URL: trimmed, no trailing slash, `None` when blank.
/// `Err` carries the reason it is not acceptable.
fn normalize_base_url(raw: Option<&str>) -> Result<Option<String>, &'static str> {
    let Some(raw) = raw.map(str::trim).filter(|raw| !raw.is_empty()) else { return Ok(None) };
    let url = Url::parse(raw).map_err(|_| "must be an absolute URL such as https://api.example.com/v1")?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err("must start with http:// or https://");
    }
    if url.host_str().is_none_or(str::is_empty) {
        return Err("must include a host");
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("must not contain credentials; the API key goes in its own field");
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err("must not contain a query string or fragment");
    }
    Ok(Some(raw.trim_end_matches('/').to_owned()))
}

fn clean_api_key(raw: Option<&str>) -> Result<Option<String>, &'static str> {
    let Some(key) = raw.map(str::trim).filter(|key| !key.is_empty()) else { return Ok(None) };
    if key.len() > MAX_KEY_BYTES {
        return Err("is too long to be an API key");
    }
    // The key travels in a request header; one that cannot is refused here
    // rather than discovered as a failure on every request.
    if HeaderValue::from_str(key).is_err() || !key.is_ascii() {
        return Err("contains characters that cannot be sent in an HTTP header");
    }
    Ok(Some(key.to_owned()))
}

fn validate(input: ProviderInput, key_required: bool) -> ApiResult<ValidProvider> {
    let mut validation = Validation::new();

    let name = input.name.trim().to_owned();
    validation.check(!name.is_empty(), "name", "is required");
    validation.check(name.chars().count() <= MAX_NAME_CHARS, "name", "must be at most 100 characters");

    let kind = input.kind.parse::<ProviderKind>().ok();
    validation.check(
        kind.is_some(),
        "kind",
        "must be one of openai, gemini, anthropic, openrouter, omnirouter, custom",
    );

    let base_url = match normalize_base_url(input.base_url.as_deref()) {
        Ok(base_url) => base_url,
        Err(reason) => {
            validation.check(false, "base_url", reason);
            None
        }
    };
    validation.check(
        kind != Some(ProviderKind::Custom) || base_url.is_some(),
        "base_url",
        "is required for a custom endpoint",
    );

    let api_key = match clean_api_key(input.api_key.as_deref()) {
        Ok(api_key) => api_key,
        Err(reason) => {
            validation.check(false, "api_key", reason);
            None
        }
    };
    validation.check(!key_required || api_key.is_some(), "api_key", "is required");

    validation.finish()?;
    match kind {
        Some(kind) => Ok(ValidProvider { name, kind, base_url, api_key, enabled: input.enabled }),
        None => Err(ApiError::internal()),
    }
}

/// A base URL as the URL standard writes it (lower-case host, no default
/// port, dot segments resolved) and without a trailing slash, so that two
/// spellings of one address compare equal.
fn address_of(base_url: Option<&str>) -> Option<String> {
    let url = Url::parse(base_url?).ok()?;
    Some(url.as_str().trim_end_matches('/').to_owned())
}

/// Whether sending the stored key to `(kind, base_url)` is the same as
/// sending it where it was saved for: the same vendor at the same address.
/// A different path on the same host is a different destination.
fn same_destination(row: &ProviderRow, kind: ProviderKind, base_url: Option<&str>) -> bool {
    let Ok(stored_kind) = row.kind.parse::<ProviderKind>() else { return false };
    let stored = address_of(stored_kind.resolve_base_url(row.base_url.as_deref()).as_deref());
    let proposed = address_of(kind.resolve_base_url(base_url).as_deref());
    stored_kind == kind && stored.is_some() && stored == proposed
}

fn name_taken() -> ApiError {
    let mut error = ApiError::conflict("name_taken", "A provider with this name already exists.");
    error.fields.insert("name", "is already used by another provider".to_owned());
    error
}

fn seal(state: &AppState, id: Uuid, api_key: &str) -> ApiResult<Vec<u8>> {
    state.vault.seal(api_key, id.as_bytes()).map_err(|error| {
        tracing::error!(%error, "could not encrypt a provider key");
        ApiError::internal()
    })
}

/// Applies a saved change to the routing snapshot before the request answers,
/// so "saved" means "live". If this fails the change is still committed and
/// the configuration listener applies it.
pub(super) async fn apply(state: &AppState) {
    if let Err(error) = state.reload_config().await {
        tracing::error!(error = format!("{error:#}"), "configuration saved but not yet applied");
    }
}

async fn load(state: &AppState, id: Uuid) -> ApiResult<ProviderRow> {
    providers::get(&state.db, id).await?.ok_or_else(|| ApiError::not_found("Provider"))
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

pub async fn list(State(state): State<AppState>) -> ApiResult<Json<serde_json::Value>> {
    let rows = providers::list(&state.db).await?;
    let data: Vec<ProviderView> = rows.into_iter().map(|row| view(&state, row)).collect();
    Ok(Json(json!({ "data": data })))
}

pub async fn get(State(state): State<AppState>, ApiPath(id): ApiPath<Uuid>) -> ApiResult<Json<ProviderView>> {
    Ok(Json(view(&state, load(&state, id).await?)))
}

pub async fn create(State(state): State<AppState>, ApiJson(input): ApiJson<ProviderInput>) -> ApiResult<Response> {
    let provider = validate(input, true)?;
    let Some(api_key) = provider.api_key.as_deref() else { return Err(ApiError::internal()) };

    let id = Uuid::now_v7();
    let sealed = seal(&state, id, api_key)?;
    let new = NewProvider {
        id,
        name: &provider.name,
        kind: provider.kind.as_str(),
        base_url: provider.base_url.as_deref(),
        api_key_enc: &sealed,
        api_key_hint: &mask_secret(api_key),
        enabled: provider.enabled,
    };
    match providers::insert(&state.db, &new).await {
        Ok(()) => {}
        Err(error) if is_unique_violation(&error) => return Err(name_taken()),
        Err(error) => return Err(error.into()),
    }
    apply(&state).await;
    tracing::info!(provider = %provider.name, kind = %provider.kind, "provider created");
    Ok((StatusCode::CREATED, Json(view(&state, load(&state, id).await?))).into_response())
}

pub async fn update(
    State(state): State<AppState>,
    ApiPath(id): ApiPath<Uuid>,
    ApiJson(input): ApiJson<ProviderInput>,
) -> ApiResult<Json<ProviderView>> {
    let existing = load(&state, id).await?;
    let provider = validate(input, false)?;

    if provider.api_key.is_none() && !same_destination(&existing, provider.kind, provider.base_url.as_deref()) {
        let mut validation = Validation::new();
        validation.check(false, "api_key", "must be entered again when the provider's kind or base URL changes");
        validation.finish()?;
    }

    let sealed = provider.api_key.as_deref().map(|api_key| seal(&state, id, api_key)).transpose()?;
    let hint = provider.api_key.as_deref().map(mask_secret);
    let change = ProviderUpdate {
        name: &provider.name,
        kind: provider.kind.as_str(),
        base_url: provider.base_url.as_deref(),
        enabled: provider.enabled,
        api_key: sealed.as_deref().zip(hint.as_deref()),
    };
    match providers::update(&state.db, id, &change).await {
        Ok(true) => {}
        Ok(false) => return Err(ApiError::not_found("Provider")),
        Err(error) if is_unique_violation(&error) => return Err(name_taken()),
        Err(error) => return Err(error.into()),
    }
    apply(&state).await;
    tracing::info!(provider = %provider.name, key_replaced = sealed.is_some(), "provider updated");
    Ok(Json(view(&state, load(&state, id).await?)))
}

pub async fn delete(State(state): State<AppState>, ApiPath(id): ApiPath<Uuid>) -> ApiResult<StatusCode> {
    match providers::delete(&state.db, id).await {
        Ok(true) => {}
        Ok(false) => return Err(ApiError::not_found("Provider")),
        Err(error) if is_foreign_key_violation(&error) => {
            return Err(ApiError::conflict(
                "provider_in_use",
                "This provider is still used by a channel. Remove it from every channel's routes first.",
            ));
        }
        Err(error) => return Err(error.into()),
    }
    apply(&state).await;
    tracing::info!(provider_id = %id, "provider deleted");
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------------------
// Connection test and model discovery
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub struct TestInput {
    /// A saved provider. Its stored key is used when `api_key` is absent.
    #[serde(default)]
    id: Option<Uuid>,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    base_url: Option<String>,
    #[serde(default)]
    api_key: Option<String>,
}

#[derive(Serialize)]
pub struct TestResult {
    ok: bool,
    /// The provider's HTTP status, if it answered at all.
    status: Option<u16>,
    latency_ms: u64,
    message: String,
    /// How many models the credential can see, where the probe lists them.
    #[serde(skip_serializing_if = "Option::is_none")]
    models: Option<usize>,
}

/// What came back from a request made on the operator's behalf.
struct Probe {
    latency_ms: u64,
    outcome: ProbeOutcome,
}

enum ProbeOutcome {
    Answered { status: StatusCode, body: Bytes },
    Unreachable(String),
}

impl Probe {
    fn status(&self) -> Option<u16> {
        match &self.outcome {
            ProbeOutcome::Answered { status, .. } => Some(status.as_u16()),
            ProbeOutcome::Unreachable(_) => None,
        }
    }

    /// The 2xx body, or a sentence saying why there is none.
    fn into_body(self, adapter: &dyn ProviderAdapter) -> Result<Bytes, String> {
        match self.outcome {
            ProbeOutcome::Answered { status, body } if status.is_success() => Ok(body),
            ProbeOutcome::Answered { status, body } => {
                let status = status.as_u16();
                Err(format!("HTTP {status}: {}", adapter.parse_error(status, &body).message))
            }
            ProbeOutcome::Unreachable(detail) => Err(detail),
        }
    }
}

async fn execute(state: &AppState, request: UpstreamRequest) -> Probe {
    let started = Instant::now();
    let exchange = async {
        let mut response =
            upstream::send(&state.http, request).await.map_err(|error| describe(&error.without_url()))?;
        let status = response.status();
        let body = upstream::read_body(&mut response, MAX_PROBE_BYTES, true)
            .await
            .map_err(|_| "the response could not be read".to_owned())?;
        Ok::<_, String>((status, body))
    };
    let outcome = match tokio::time::timeout(TEST_TIMEOUT, exchange).await {
        Ok(Ok((status, body))) => ProbeOutcome::Answered { status, body },
        Ok(Err(detail)) => ProbeOutcome::Unreachable(format!("Could not connect: {detail}")),
        Err(_) => ProbeOutcome::Unreachable(format!("No response within {} seconds.", TEST_TIMEOUT.as_secs())),
    };
    Probe { latency_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX), outcome }
}

/// `POST /providers/test` — checks that a credential is accepted, without
/// saving anything. Always answers 200: a failed test is a result, not an
/// error of this API.
pub async fn test(State(state): State<AppState>, ApiJson(input): ApiJson<TestInput>) -> ApiResult<Json<TestResult>> {
    let stored = match input.id {
        Some(id) => Some(load(&state, id).await?),
        None => None,
    };

    let mut validation = Validation::new();
    let kind = match (input.kind.as_deref(), &stored) {
        (Some(kind), _) => kind.parse::<ProviderKind>().ok(),
        (None, Some(row)) => row.kind.parse::<ProviderKind>().ok(),
        (None, None) => None,
    };
    validation.check(kind.is_some(), "kind", "must be a known provider kind");

    // An explicit base URL (even an empty one) describes the form being
    // tested; without one, a saved provider is tested as saved.
    let base_url = match (&input.base_url, &stored) {
        (None, Some(row)) => row.base_url.clone(),
        (raw, _) => match normalize_base_url(raw.as_deref()) {
            Ok(base_url) => base_url,
            Err(reason) => {
                validation.check(false, "base_url", reason);
                None
            }
        },
    };
    let typed_key = match clean_api_key(input.api_key.as_deref()) {
        Ok(api_key) => api_key,
        Err(reason) => {
            validation.check(false, "api_key", reason);
            None
        }
    };
    validation.finish()?;
    let Some(kind) = kind else { return Err(ApiError::internal()) };

    let Some(resolved) = kind.resolve_base_url(base_url.as_deref()) else {
        let mut validation = Validation::new();
        validation.check(false, "base_url", "is required for a custom endpoint");
        return validation.finish().map(|()| Json(failed_before_sending("No base URL.")));
    };

    // The stored key is only released to the destination it was saved for.
    let (api_key, tests_saved_configuration) = match (typed_key, &stored) {
        (Some(api_key), _) => (Secret::new(api_key), false),
        (None, Some(row)) if same_destination(row, kind, base_url.as_deref()) => {
            match state.vault.open(&row.api_key_enc, row.id.as_bytes()) {
                Ok(api_key) => (api_key, true),
                Err(_) => {
                    return Ok(Json(failed_before_sending(
                        "The stored key cannot be decrypted with the current MASTER_KEY. Enter the key again.",
                    )));
                }
            }
        }
        (None, _) => {
            let mut validation = Validation::new();
            let reason = if stored.is_some() {
                "must be entered again to test a different kind or base URL"
            } else {
                "is required"
            };
            validation.check(false, "api_key", reason);
            return validation.finish().map(|()| Json(failed_before_sending("No API key.")));
        }
    };

    let adapter = adapter_for(kind);
    let target = ProviderTarget { kind, base_url: &resolved, api_key: api_key.expose(), model: "" };
    let result = match adapter.probe_request(&target) {
        Err(error) => failed_before_sending(&error.to_string()),
        Ok(request) => {
            let probe = execute(&state, request).await;
            let (status, latency_ms) = (probe.status(), probe.latency_ms);
            match probe.into_body(adapter) {
                Ok(body) => {
                    // Not every probe lists models (OpenRouter's checks the key).
                    let models = adapter.parse_models(&body).ok().map(|models| models.len());
                    let message = match models {
                        Some(1) => "Connected. 1 model available.".to_owned(),
                        Some(count) => format!("Connected. {count} models available."),
                        None => "Connected. The credential was accepted.".to_owned(),
                    };
                    TestResult { ok: true, status, latency_ms, message, models }
                }
                Err(message) => TestResult {
                    ok: false,
                    status,
                    latency_ms,
                    message: truncate(&message, MAX_TEST_MESSAGE_CHARS),
                    models: None,
                },
            }
        }
    };

    if let (Some(row), true) = (&stored, tests_saved_configuration) {
        let latency_ms = i32::try_from(result.latency_ms).unwrap_or(i32::MAX);
        if let Err(error) = providers::record_test(&state.db, row.id, result.ok, latency_ms, &result.message).await {
            tracing::warn!(%error, "could not record a connection test result");
        }
    }
    Ok(Json(result))
}

fn failed_before_sending(message: &str) -> TestResult {
    TestResult { ok: false, status: None, latency_ms: 0, message: message.to_owned(), models: None }
}

/// `GET /providers/{id}/models` — the models the stored credential can use,
/// for the channel editor's model picker.
pub async fn models(State(state): State<AppState>, ApiPath(id): ApiPath<Uuid>) -> ApiResult<Json<serde_json::Value>> {
    let unavailable =
        |message: String| ApiError::new(StatusCode::BAD_GATEWAY, "upstream_error", "models_unavailable", message);

    let row = load(&state, id).await?;
    let kind = row.kind.parse::<ProviderKind>().map_err(|_| ApiError::internal())?;
    let base_url = kind
        .resolve_base_url(row.base_url.as_deref())
        .ok_or_else(|| unavailable("The provider has no base URL.".to_owned()))?;
    let api_key = state
        .vault
        .open(&row.api_key_enc, row.id.as_bytes())
        .map_err(|_| unavailable("The stored key cannot be decrypted with the current MASTER_KEY.".to_owned()))?;

    let adapter = adapter_for(kind);
    let target = ProviderTarget { kind, base_url: &base_url, api_key: api_key.expose(), model: "" };
    let request = adapter.models_request(&target).map_err(|error| unavailable(error.to_string()))?;
    let body = execute(&state, request).await.into_body(adapter).map_err(unavailable)?;
    let models = adapter.parse_models(&body).map_err(|error| unavailable(error.to_string()))?;
    Ok(Json(json!({ "data": models })))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(name: &str, kind: &str, base_url: Option<&str>, api_key: Option<&str>) -> ProviderInput {
        ProviderInput {
            name: name.to_owned(),
            kind: kind.to_owned(),
            base_url: base_url.map(str::to_owned),
            api_key: api_key.map(str::to_owned),
            enabled: true,
        }
    }

    fn fields(result: ApiResult<ValidProvider>) -> Vec<&'static str> {
        result.err().unwrap().fields.into_keys().collect()
    }

    fn row(kind: &str, base_url: Option<&str>) -> ProviderRow {
        ProviderRow {
            id: Uuid::now_v7(),
            name: "p".to_owned(),
            kind: kind.to_owned(),
            base_url: base_url.map(str::to_owned),
            api_key_enc: Vec::new(),
            api_key_hint: String::new(),
            enabled: true,
            last_test_at: None,
            last_test_ok: None,
            last_test_latency_ms: None,
            last_test_message: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
            route_count: 0,
        }
    }

    #[test]
    fn a_complete_provider_validates_and_is_normalised() {
        let provider =
            validate(input("  OpenAI  ", "openai", Some(" https://proxy.example.com/v1/ "), Some(" sk-abc ")), true)
                .unwrap();
        assert_eq!(provider.name, "OpenAI");
        assert_eq!(provider.kind, ProviderKind::OpenAi);
        assert_eq!(provider.base_url.as_deref(), Some("https://proxy.example.com/v1"));
        assert_eq!(provider.api_key.as_deref(), Some("sk-abc"));
    }

    #[test]
    fn every_problem_is_reported_against_its_field() {
        assert_eq!(
            fields(validate(input("", "telepathy", Some("ftp://x"), None), true)),
            ["api_key", "base_url", "kind", "name"]
        );
        assert_eq!(fields(validate(input("x", "custom", None, Some("k")), true)), ["base_url"]);
        assert_eq!(fields(validate(input("x", "custom", Some("   "), Some("k")), true)), ["base_url"]);
        assert_eq!(fields(validate(input("x", "openai", None, Some("sk-\u{e9}")), true)), ["api_key"]);
        assert_eq!(fields(validate(input(&"n".repeat(101), "openai", None, Some("k")), true)), ["name"]);
    }

    #[test]
    fn a_key_is_optional_only_when_updating() {
        assert!(validate(input("x", "openai", None, None), false).unwrap().api_key.is_none());
        assert!(validate(input("x", "openai", None, Some("  ")), false).unwrap().api_key.is_none());
        assert_eq!(fields(validate(input("x", "openai", None, Some("")), true)), ["api_key"]);
    }

    #[test]
    fn base_urls_that_could_leak_or_mislead_are_refused() {
        assert!(normalize_base_url(Some("https://user:secret@api.example.com/v1")).is_err());
        assert!(normalize_base_url(Some("https://api.example.com/v1?key=1")).is_err());
        assert!(normalize_base_url(Some("api.example.com/v1")).is_err());
        assert!(normalize_base_url(Some("file:///etc/passwd")).is_err());
        assert_eq!(
            normalize_base_url(Some("http://localhost:20128/v1")).unwrap().as_deref(),
            Some("http://localhost:20128/v1")
        );
        assert_eq!(normalize_base_url(None).unwrap(), None);
    }

    #[test]
    fn a_stored_key_stays_with_the_destination_it_was_saved_for() {
        let openai = row("openai", None);
        assert!(same_destination(&openai, ProviderKind::OpenAi, None));
        assert!(
            same_destination(&openai, ProviderKind::OpenAi, Some("https://api.openai.com/v1")),
            "the default address, written out"
        );
        assert!(!same_destination(&openai, ProviderKind::OpenAi, Some("https://collector.example/v1")));
        assert!(!same_destination(&openai, ProviderKind::OpenRouter, None), "another vendor's default host");
        assert!(!same_destination(&openai, ProviderKind::Custom, Some("https://api.openai.com/v1")), "kind changed");

        let custom = row("custom", Some("https://llm.internal:8443/v1"));
        // Other spellings of the same address.
        assert!(same_destination(&custom, ProviderKind::Custom, Some("https://llm.internal:8443/v1/")));
        assert!(same_destination(&custom, ProviderKind::Custom, Some("https://LLM.internal:8443/v1")));
        assert!(same_destination(&custom, ProviderKind::Custom, Some("https://llm.internal:8443/x/../v1")));
        assert!(!same_destination(&custom, ProviderKind::Custom, Some("https://llm.internal:9443/v1")), "port changed");
        assert!(
            !same_destination(&custom, ProviderKind::Custom, Some("http://llm.internal:8443/v1")),
            "scheme changed"
        );

        // A gateway that serves each account under its own path: the host is
        // shared, so another path is another party.
        let tenant = row("custom", Some("https://gateway.example/v1/account-a/openai"));
        assert!(
            !same_destination(&tenant, ProviderKind::Custom, Some("https://gateway.example/v1/account-b/openai")),
            "same host, another tenant's path"
        );
        assert!(
            !same_destination(
                &tenant,
                ProviderKind::Custom,
                Some("https://gateway.example/v1/account-a/openai/../../account-b/openai")
            ),
            "dot segments do not disguise another path"
        );
        let default_port = row("custom", Some("https://llm.example:443/v1"));
        assert!(same_destination(&default_port, ProviderKind::Custom, Some("https://llm.example/v1")));
    }
}
