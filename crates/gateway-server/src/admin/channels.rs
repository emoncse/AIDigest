//! Channels: the client-facing API surfaces and their routing.

use std::collections::{HashMap, HashSet};

use axum::Json;
use axum::extract::State;
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use gateway_core::crypto::generate_channel_key;
use gateway_core::routing::monotonic_ms;
use gateway_core::{HealthSnapshot, InjectionMode, RoutingMode};
use http::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use super::extract::{ApiJson, ApiPath};
use super::providers::apply;
use crate::db::channels::{self, ChannelFields, ChannelRow, RouteFields, RouteRow};
use crate::db::{is_foreign_key_violation, is_unique_violation};
use crate::error::{ApiError, ApiResult, Validation};
use crate::state::AppState;

const MAX_NAME_CHARS: usize = 100;
const MAX_DESCRIPTION_CHARS: usize = 1_000;
const MAX_PROMPT_CHARS: usize = 200_000;
const MAX_MODEL_CHARS: usize = 200;
const MAX_ROUTES: usize = 64;
pub const MIN_TIMEOUT_MS: i64 = 1_000;
pub const MAX_TIMEOUT_MS: i64 = 900_000;
pub const DEFAULT_TIMEOUT_MS: i64 = 120_000;

// ---------------------------------------------------------------------------
// Representation
// ---------------------------------------------------------------------------

#[derive(Serialize)]
pub struct ChannelView {
    id: Uuid,
    name: String,
    description: String,
    /// The first characters of the key; the key itself is shown only once.
    key_prefix: String,
    system_prompt: String,
    injection_mode: String,
    routing_mode: String,
    timeout_ms: i32,
    enabled: bool,
    routes: Vec<RouteView>,
    key_rotated_at: DateTime<Utc>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

#[derive(Serialize)]
pub struct RouteView {
    id: Uuid,
    provider_id: Uuid,
    provider_name: String,
    provider_kind: String,
    provider_enabled: bool,
    /// Empty means "forward the model the client asked for".
    model: String,
    priority: i32,
    weight: i32,
    enabled: bool,
    /// Whether the live router is currently using this route. A route is
    /// inactive when it or its provider is disabled, or the provider's key
    /// cannot be decrypted.
    active: bool,
    /// Circuit-breaker state, for active routes.
    health: Option<HealthSnapshot>,
}

/// A channel together with the key that was just minted for it.
#[derive(Serialize)]
struct ChannelWithKey {
    #[serde(flatten)]
    channel: ChannelView,
    api_key: String,
}

fn view(state: &AppState, row: ChannelRow, routes: Vec<RouteRow>) -> ChannelView {
    let live = state.cache.channel_by_id(row.id);
    let live_routes: HashSet<Uuid> =
        live.iter().flat_map(|channel| channel.router.routes().iter().map(|route| route.id)).collect();
    let now_ms = monotonic_ms();

    let routes = routes
        .into_iter()
        .map(|route| {
            let active = live_routes.contains(&route.id);
            RouteView {
                health: active
                    .then(|| state.cache.route_health(route.id))
                    .flatten()
                    .map(|health| health.snapshot(now_ms)),
                active,
                id: route.id,
                provider_id: route.provider_id,
                provider_name: route.provider_name,
                provider_kind: route.provider_kind,
                provider_enabled: route.provider_enabled,
                model: route.model,
                priority: route.priority,
                weight: route.weight,
                enabled: route.enabled,
            }
        })
        .collect();

    ChannelView {
        id: row.id,
        name: row.name,
        description: row.description,
        key_prefix: row.key_prefix,
        system_prompt: row.system_prompt,
        injection_mode: row.injection_mode,
        routing_mode: row.routing_mode,
        timeout_ms: row.timeout_ms,
        enabled: row.enabled,
        routes,
        key_rotated_at: row.key_rotated_at,
        created_at: row.created_at,
        updated_at: row.updated_at,
    }
}

async fn load(state: &AppState, id: Uuid) -> ApiResult<ChannelView> {
    let row = channels::get(&state.db, id).await?.ok_or_else(|| ApiError::not_found("Channel"))?;
    let routes = channels::routes(&state.db, Some(id)).await?;
    Ok(view(state, row, routes))
}

// ---------------------------------------------------------------------------
// Input
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub struct ChannelInput {
    #[serde(default)]
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    system_prompt: String,
    #[serde(default)]
    injection_mode: Option<String>,
    #[serde(default)]
    routing_mode: Option<String>,
    #[serde(default)]
    timeout_ms: Option<i64>,
    #[serde(default = "yes")]
    enabled: bool,
    #[serde(default)]
    routes: Vec<RouteInput>,
}

#[derive(Deserialize)]
pub struct RouteInput {
    provider_id: Uuid,
    #[serde(default)]
    model: String,
    /// Defaults to the route's position in the list.
    #[serde(default)]
    priority: Option<i32>,
    #[serde(default)]
    weight: Option<i64>,
    #[serde(default = "yes")]
    enabled: bool,
}

fn yes() -> bool {
    true
}

#[derive(Debug)]
struct ValidChannel {
    name: String,
    description: String,
    system_prompt: String,
    injection_mode: InjectionMode,
    routing_mode: RoutingMode,
    timeout_ms: i32,
    enabled: bool,
    routes: Vec<RouteFields>,
}

fn validate(input: ChannelInput) -> ApiResult<ValidChannel> {
    let mut validation = Validation::new();

    let name = input.name.trim().to_owned();
    validation.check(!name.is_empty(), "name", "is required");
    validation.check(name.chars().count() <= MAX_NAME_CHARS, "name", "must be at most 100 characters");
    validation.check(
        input.description.chars().count() <= MAX_DESCRIPTION_CHARS,
        "description",
        "must be at most 1000 characters",
    );
    validation.check(
        input.system_prompt.chars().count() <= MAX_PROMPT_CHARS,
        "system_prompt",
        "must be at most 200000 characters",
    );
    validation.check(!input.system_prompt.contains('\0'), "system_prompt", "must not contain NUL characters");

    let injection_mode = input.injection_mode.as_deref().map_or(Ok(InjectionMode::Prepend), str::parse);
    validation.check(injection_mode.is_ok(), "injection_mode", "must be one of prepend, override, append");
    let routing_mode = input.routing_mode.as_deref().map_or(Ok(RoutingMode::Sequential), str::parse);
    validation.check(routing_mode.is_ok(), "routing_mode", "must be one of sequential, round_robin, weighted");

    let timeout_ms = input.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS);
    validation.check(
        (MIN_TIMEOUT_MS..=MAX_TIMEOUT_MS).contains(&timeout_ms),
        "timeout_ms",
        "must be between 1000 and 900000",
    );

    validation.check(input.routes.len() <= MAX_ROUTES, "routes", "a channel can have at most 64 routes");
    let mut seen = HashSet::new();
    let mut routes = Vec::with_capacity(input.routes.len());
    for (position, route) in input.routes.into_iter().enumerate() {
        let model = route.model.trim().to_owned();
        validation.check(
            model.chars().count() <= MAX_MODEL_CHARS && !model.chars().any(char::is_control),
            "routes",
            format!("route {}: the model id is not valid", position + 1),
        );
        validation.check(
            seen.insert((route.provider_id, model.clone())),
            "routes",
            format!("route {}: this provider and model are already listed", position + 1),
        );
        let weight = route.weight.unwrap_or(0);
        validation.check(
            (0..=100).contains(&weight),
            "routes",
            format!("route {}: weight must be between 0 and 100", position + 1),
        );
        routes.push(RouteFields {
            provider_id: route.provider_id,
            model,
            priority: route.priority.unwrap_or(i32::try_from(position).unwrap_or(i32::MAX)),
            weight: i32::try_from(weight).unwrap_or(0),
            enabled: route.enabled,
        });
    }

    // Weights are shares, so they need not add up to 100 — but a weighted
    // channel whose enabled routes all weigh nothing has no distribution.
    let enabled_weight: i64 = routes.iter().filter(|route| route.enabled).map(|route| i64::from(route.weight)).sum();
    validation.check(
        !matches!(routing_mode, Ok(RoutingMode::Weighted))
            || enabled_weight > 0
            || !routes.iter().any(|route| route.enabled),
        "routes",
        "weighted routing needs at least one enabled route with a weight above zero",
    );

    validation.finish()?;
    match (injection_mode, routing_mode, i32::try_from(timeout_ms)) {
        (Ok(injection_mode), Ok(routing_mode), Ok(timeout_ms)) => Ok(ValidChannel {
            name,
            description: input.description.trim().to_owned(),
            system_prompt: input.system_prompt,
            injection_mode,
            routing_mode,
            timeout_ms,
            enabled: input.enabled,
            routes,
        }),
        _ => Err(ApiError::internal()),
    }
}

impl ValidChannel {
    fn fields(&self) -> ChannelFields<'_> {
        ChannelFields {
            name: &self.name,
            description: &self.description,
            system_prompt: &self.system_prompt,
            injection_mode: self.injection_mode.as_str(),
            routing_mode: self.routing_mode.as_str(),
            timeout_ms: self.timeout_ms,
            enabled: self.enabled,
        }
    }
}

/// Turns the constraint a write tripped over into something a form can show.
fn write_error(error: sqlx::Error) -> ApiError {
    if is_unique_violation(&error) {
        let mut conflict = ApiError::conflict("name_taken", "A channel with this name already exists.");
        conflict.fields.insert("name", "is already used by another channel".to_owned());
        return conflict;
    }
    if is_foreign_key_violation(&error) {
        let mut validation = Validation::new();
        validation.check(false, "routes", "a route refers to a provider that does not exist");
        return validation.finish().err().unwrap_or_else(ApiError::internal);
    }
    error.into()
}

fn mint_key() -> ApiResult<gateway_core::crypto::ChannelKey> {
    generate_channel_key().map_err(|error| {
        tracing::error!(%error, "could not generate a channel key");
        ApiError::internal()
    })
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

pub async fn list(State(state): State<AppState>) -> ApiResult<Json<serde_json::Value>> {
    let rows = channels::list(&state.db).await?;
    let mut routes_by_channel: HashMap<Uuid, Vec<RouteRow>> = HashMap::new();
    for route in channels::routes(&state.db, None).await? {
        routes_by_channel.entry(route.channel_id).or_default().push(route);
    }
    let data: Vec<ChannelView> = rows
        .into_iter()
        .map(|row| {
            let routes = routes_by_channel.remove(&row.id).unwrap_or_default();
            view(&state, row, routes)
        })
        .collect();
    Ok(Json(json!({ "data": data })))
}

pub async fn get(State(state): State<AppState>, ApiPath(id): ApiPath<Uuid>) -> ApiResult<Json<ChannelView>> {
    Ok(Json(load(&state, id).await?))
}

/// Creates a channel and returns it together with its API key — the only time
/// the key is ever shown.
pub async fn create(State(state): State<AppState>, ApiJson(input): ApiJson<ChannelInput>) -> ApiResult<Response> {
    let channel = validate(input)?;
    let key = mint_key()?;
    let id = Uuid::now_v7();
    channels::create(&state.db, id, &key.hash, &key.prefix, &channel.fields(), &channel.routes)
        .await
        .map_err(write_error)?;
    apply(&state).await;
    tracing::info!(channel = %channel.name, routes = channel.routes.len(), "channel created");

    let body = ChannelWithKey { channel: load(&state, id).await?, api_key: key.plaintext.expose().to_owned() };
    Ok((StatusCode::CREATED, Json(body)).into_response())
}

pub async fn update(
    State(state): State<AppState>,
    ApiPath(id): ApiPath<Uuid>,
    ApiJson(input): ApiJson<ChannelInput>,
) -> ApiResult<Json<ChannelView>> {
    let channel = validate(input)?;
    if !channels::update(&state.db, id, &channel.fields(), &channel.routes).await.map_err(write_error)? {
        return Err(ApiError::not_found("Channel"));
    }
    apply(&state).await;
    tracing::info!(channel = %channel.name, routes = channel.routes.len(), "channel updated");
    Ok(Json(load(&state, id).await?))
}

pub async fn delete(State(state): State<AppState>, ApiPath(id): ApiPath<Uuid>) -> ApiResult<StatusCode> {
    if !channels::delete(&state.db, id).await? {
        return Err(ApiError::not_found("Channel"));
    }
    apply(&state).await;
    tracing::info!(channel_id = %id, "channel deleted");
    Ok(StatusCode::NO_CONTENT)
}

/// Replaces the channel's key. The old key stops working as soon as this
/// returns; the new one is in the response and nowhere else.
pub async fn regenerate_key(State(state): State<AppState>, ApiPath(id): ApiPath<Uuid>) -> ApiResult<Response> {
    let key = mint_key()?;
    if !channels::rotate_key(&state.db, id, &key.hash, &key.prefix).await? {
        return Err(ApiError::not_found("Channel"));
    }
    apply(&state).await;
    tracing::info!(channel_id = %id, "channel key regenerated");

    let body = ChannelWithKey { channel: load(&state, id).await?, api_key: key.plaintext.expose().to_owned() };
    Ok(Json(body).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn route(provider_id: Uuid, model: &str, weight: i64, enabled: bool) -> RouteInput {
        RouteInput { provider_id, model: model.to_owned(), priority: None, weight: Some(weight), enabled }
    }

    fn input(routing_mode: &str, routes: Vec<RouteInput>) -> ChannelInput {
        ChannelInput {
            name: " support ".to_owned(),
            description: String::new(),
            system_prompt: "Be brief.".to_owned(),
            injection_mode: None,
            routing_mode: Some(routing_mode.to_owned()),
            timeout_ms: None,
            enabled: true,
            routes,
        }
    }

    fn problem(result: ApiResult<ValidChannel>) -> (Vec<&'static str>, String) {
        let error = result.unwrap_err();
        (error.fields.keys().copied().collect(), error.message)
    }

    #[test]
    fn defaults_are_filled_in_and_routes_keep_their_order() {
        let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
        let channel = validate(input("sequential", vec![route(a, " gpt-x ", 0, true), route(b, "", 0, true)])).unwrap();
        assert_eq!(channel.name, "support");
        assert_eq!(channel.injection_mode, InjectionMode::Prepend);
        assert_eq!(channel.timeout_ms, 120_000);
        assert_eq!(channel.routes[0].model, "gpt-x");
        assert_eq!([channel.routes[0].priority, channel.routes[1].priority], [0, 1]);
    }

    #[test]
    fn the_same_provider_and_model_cannot_be_listed_twice() {
        let provider = Uuid::now_v7();
        let (fields, message) =
            problem(validate(input("round_robin", vec![route(provider, "m", 0, true), route(provider, "m", 0, true)])));
        assert_eq!(fields, ["routes"]);
        assert!(message.contains("route 2"));

        // The same provider with two different models is a legitimate setup.
        assert!(
            validate(input("round_robin", vec![route(provider, "m", 0, true), route(provider, "n", 0, true)])).is_ok()
        );
    }

    #[test]
    fn weighted_routing_needs_a_weight_on_an_enabled_route() {
        let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
        let (fields, message) =
            problem(validate(input("weighted", vec![route(a, "m", 0, true), route(b, "m", 60, false)])));
        assert_eq!(fields, ["routes"]);
        assert!(message.contains("weight above zero"));

        assert!(validate(input("weighted", vec![route(a, "m", 50, true), route(b, "m", 30, true)])).is_ok());
        // Shares need not total 100.
        assert!(validate(input("weighted", vec![route(a, "m", 1, true)])).is_ok());
        // A channel with nothing enabled yet is allowed in any mode.
        assert!(validate(input("weighted", vec![])).is_ok());
    }

    #[test]
    fn out_of_range_values_are_reported_together() {
        let mut bad = input("fastest", vec![route(Uuid::now_v7(), "m", 101, true)]);
        bad.name = String::new();
        bad.injection_mode = Some("replace".to_owned());
        bad.timeout_ms = Some(999);
        let (fields, _) = problem(validate(bad));
        assert_eq!(fields, ["injection_mode", "name", "routes", "routing_mode", "timeout_ms"]);
    }
}
