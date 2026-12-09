//! Channels, their routes, and the rows the routing cache is built from.

use chrono::{DateTime, Utc};
use sqlx::{Connection, PgConnection, PgPool};
use uuid::Uuid;

#[derive(Debug)]
pub struct ChannelRow {
    pub id: Uuid,
    pub name: String,
    pub description: String,
    pub key_prefix: String,
    pub system_prompt: String,
    pub injection_mode: String,
    pub routing_mode: String,
    pub timeout_ms: i32,
    pub enabled: bool,
    pub key_rotated_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// A route joined with the provider it points at, for display.
#[derive(Debug)]
pub struct RouteRow {
    pub id: Uuid,
    pub channel_id: Uuid,
    pub provider_id: Uuid,
    pub model: String,
    pub priority: i32,
    pub weight: i32,
    pub enabled: bool,
    pub provider_name: String,
    pub provider_kind: String,
    pub provider_enabled: bool,
}

pub async fn list(db: &PgPool) -> sqlx::Result<Vec<ChannelRow>> {
    sqlx::query_as!(
        ChannelRow,
        r#"
        SELECT id, name, description, key_prefix, system_prompt, injection_mode, routing_mode,
               timeout_ms, enabled, key_rotated_at, created_at, updated_at
        FROM channels
        ORDER BY created_at, id
        "#
    )
    .fetch_all(db)
    .await
}

pub async fn get(db: &PgPool, id: Uuid) -> sqlx::Result<Option<ChannelRow>> {
    sqlx::query_as!(
        ChannelRow,
        r#"
        SELECT id, name, description, key_prefix, system_prompt, injection_mode, routing_mode,
               timeout_ms, enabled, key_rotated_at, created_at, updated_at
        FROM channels
        WHERE id = $1
        "#,
        id
    )
    .fetch_optional(db)
    .await
}

/// Routes of one channel, or of every channel when `channel_id` is `None`,
/// in the order the router will consider them.
pub async fn routes(db: &PgPool, channel_id: Option<Uuid>) -> sqlx::Result<Vec<RouteRow>> {
    sqlx::query_as!(
        RouteRow,
        r#"
        SELECT r.id, r.channel_id, r.provider_id, r.model, r.priority, r.weight, r.enabled,
               p.name AS "provider_name!", p.kind AS "provider_kind!", p.enabled AS "provider_enabled!"
        FROM channel_routes r
        JOIN providers p ON p.id = r.provider_id
        WHERE $1::uuid IS NULL OR r.channel_id = $1
        ORDER BY r.channel_id, r.priority, r.created_at, r.id
        "#,
        channel_id
    )
    .fetch_all(db)
    .await
}

pub struct ChannelFields<'a> {
    pub name: &'a str,
    pub description: &'a str,
    pub system_prompt: &'a str,
    pub injection_mode: &'a str,
    pub routing_mode: &'a str,
    pub timeout_ms: i32,
    pub enabled: bool,
}

#[derive(Clone, Debug)]
pub struct RouteFields {
    pub provider_id: Uuid,
    pub model: String,
    pub priority: i32,
    pub weight: i32,
    pub enabled: bool,
}

pub async fn create(
    db: &PgPool,
    id: Uuid,
    key_hash: &[u8],
    key_prefix: &str,
    fields: &ChannelFields<'_>,
    routes: &[RouteFields],
) -> sqlx::Result<()> {
    let mut connection = db.acquire().await?;
    let mut transaction = connection.begin().await?;
    sqlx::query!(
        r#"
        INSERT INTO channels (id, name, description, key_hash, key_prefix, system_prompt,
                              injection_mode, routing_mode, timeout_ms, enabled)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
        "#,
        id,
        fields.name,
        fields.description,
        key_hash,
        key_prefix,
        fields.system_prompt,
        fields.injection_mode,
        fields.routing_mode,
        fields.timeout_ms,
        fields.enabled
    )
    .execute(&mut *transaction)
    .await?;
    replace_routes(&mut transaction, id, routes).await?;
    transaction.commit().await
}

/// Returns `false` when there is no such channel.
pub async fn update(db: &PgPool, id: Uuid, fields: &ChannelFields<'_>, routes: &[RouteFields]) -> sqlx::Result<bool> {
    let mut connection = db.acquire().await?;
    let mut transaction = connection.begin().await?;
    let result = sqlx::query!(
        r#"
        UPDATE channels
        SET name = $2, description = $3, system_prompt = $4, injection_mode = $5, routing_mode = $6,
            timeout_ms = $7, enabled = $8, updated_at = now()
        WHERE id = $1
        "#,
        id,
        fields.name,
        fields.description,
        fields.system_prompt,
        fields.injection_mode,
        fields.routing_mode,
        fields.timeout_ms,
        fields.enabled
    )
    .execute(&mut *transaction)
    .await?;
    if result.rows_affected() == 0 {
        return Ok(false);
    }
    replace_routes(&mut transaction, id, routes).await?;
    transaction.commit().await?;
    Ok(true)
}

/// Makes the channel's routes equal to `routes`.
///
/// A route is identified by its (provider, model) pair. Pairs that are kept
/// keep their row — and with it their id, which is what the circuit breaker
/// state is keyed by — so re-saving a channel does not forget which of its
/// upstreams are currently failing.
async fn replace_routes(connection: &mut PgConnection, channel_id: Uuid, routes: &[RouteFields]) -> sqlx::Result<()> {
    let ids: Vec<Uuid> = routes.iter().map(|_| Uuid::now_v7()).collect();
    let provider_ids: Vec<Uuid> = routes.iter().map(|route| route.provider_id).collect();
    let models: Vec<String> = routes.iter().map(|route| route.model.clone()).collect();
    let priorities: Vec<i32> = routes.iter().map(|route| route.priority).collect();
    let weights: Vec<i32> = routes.iter().map(|route| route.weight).collect();
    let enabled: Vec<bool> = routes.iter().map(|route| route.enabled).collect();

    sqlx::query!(
        r#"
        DELETE FROM channel_routes r
        WHERE r.channel_id = $1
          AND NOT EXISTS (
              SELECT 1
              FROM UNNEST($2::uuid[], $3::text[]) AS keep(provider_id, model)
              WHERE keep.provider_id = r.provider_id AND keep.model = r.model
          )
        "#,
        channel_id,
        &provider_ids[..],
        &models[..]
    )
    .execute(&mut *connection)
    .await?;

    sqlx::query!(
        r#"
        INSERT INTO channel_routes (id, channel_id, provider_id, model, priority, weight, enabled)
        SELECT t.id, $1, t.provider_id, t.model, t.priority, t.weight, t.enabled
        FROM UNNEST($2::uuid[], $3::uuid[], $4::text[], $5::int4[], $6::int4[], $7::bool[])
             AS t(id, provider_id, model, priority, weight, enabled)
        ON CONFLICT (channel_id, provider_id, model)
        DO UPDATE SET priority = EXCLUDED.priority, weight = EXCLUDED.weight, enabled = EXCLUDED.enabled
        "#,
        channel_id,
        &ids[..],
        &provider_ids[..],
        &models[..],
        &priorities[..],
        &weights[..],
        &enabled[..]
    )
    .execute(&mut *connection)
    .await?;
    Ok(())
}

/// Returns `false` when there is no such channel.
pub async fn rotate_key(db: &PgPool, id: Uuid, key_hash: &[u8], key_prefix: &str) -> sqlx::Result<bool> {
    let result = sqlx::query!(
        r#"
        UPDATE channels
        SET key_hash = $2, key_prefix = $3, key_rotated_at = now(), updated_at = now()
        WHERE id = $1
        "#,
        id,
        key_hash,
        key_prefix
    )
    .execute(db)
    .await?;
    Ok(result.rows_affected() > 0)
}

/// Returns `false` when there is no such channel.
pub async fn delete(db: &PgPool, id: Uuid) -> sqlx::Result<bool> {
    let result = sqlx::query!("DELETE FROM channels WHERE id = $1", id).execute(db).await?;
    Ok(result.rows_affected() > 0)
}

// ---------------------------------------------------------------------------
// Rows for the routing cache
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub struct RuntimeProvider {
    pub id: Uuid,
    pub name: String,
    pub kind: String,
    pub base_url: Option<String>,
    pub api_key_enc: Vec<u8>,
    pub enabled: bool,
}

#[derive(Debug)]
pub struct RuntimeChannel {
    pub id: Uuid,
    pub name: String,
    pub key_hash: Vec<u8>,
    pub system_prompt: String,
    pub injection_mode: String,
    pub routing_mode: String,
    pub timeout_ms: i32,
    pub enabled: bool,
}

#[derive(Debug)]
pub struct RuntimeRoute {
    pub id: Uuid,
    pub channel_id: Uuid,
    pub provider_id: Uuid,
    pub model: String,
    pub priority: i32,
    pub weight: i32,
    pub enabled: bool,
}

#[derive(Debug)]
pub struct RuntimeConfig {
    pub providers: Vec<RuntimeProvider>,
    pub channels: Vec<RuntimeChannel>,
    pub routes: Vec<RuntimeRoute>,
}

/// Reads the whole routing configuration as of a single instant, so that a
/// snapshot never pairs a channel with a provider from a different moment.
pub async fn load_runtime(db: &PgPool) -> sqlx::Result<RuntimeConfig> {
    let mut connection = db.acquire().await?;
    let mut transaction = connection.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY").execute(&mut *transaction).await?;

    let providers =
        sqlx::query_as!(RuntimeProvider, "SELECT id, name, kind, base_url, api_key_enc, enabled FROM providers")
            .fetch_all(&mut *transaction)
            .await?;
    let channels = sqlx::query_as!(
        RuntimeChannel,
        r#"
        SELECT id, name, key_hash, system_prompt, injection_mode, routing_mode, timeout_ms, enabled
        FROM channels
        "#
    )
    .fetch_all(&mut *transaction)
    .await?;
    let routes = sqlx::query_as!(
        RuntimeRoute,
        r#"
        SELECT id, channel_id, provider_id, model, priority, weight, enabled
        FROM channel_routes
        ORDER BY priority, created_at, id
        "#
    )
    .fetch_all(&mut *transaction)
    .await?;

    transaction.commit().await?;
    Ok(RuntimeConfig { providers, channels, routes })
}
