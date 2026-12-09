//! The provider vault table.

use chrono::{DateTime, Utc};
use sqlx::PgPool;
use uuid::Uuid;

#[derive(Debug)]
pub struct ProviderRow {
    pub id: Uuid,
    pub name: String,
    pub kind: String,
    pub base_url: Option<String>,
    pub api_key_enc: Vec<u8>,
    pub api_key_hint: String,
    pub enabled: bool,
    pub last_test_at: Option<DateTime<Utc>>,
    pub last_test_ok: Option<bool>,
    pub last_test_latency_ms: Option<i32>,
    pub last_test_message: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// Channel routes that point at this provider.
    pub route_count: i64,
}

pub async fn list(db: &PgPool) -> sqlx::Result<Vec<ProviderRow>> {
    sqlx::query_as!(
        ProviderRow,
        r#"
        SELECT p.id, p.name, p.kind, p.base_url, p.api_key_enc, p.api_key_hint, p.enabled,
               p.last_test_at, p.last_test_ok, p.last_test_latency_ms, p.last_test_message,
               p.created_at, p.updated_at,
               (SELECT count(*) FROM channel_routes r WHERE r.provider_id = p.id) AS "route_count!"
        FROM providers p
        ORDER BY p.created_at, p.id
        "#
    )
    .fetch_all(db)
    .await
}

pub async fn get(db: &PgPool, id: Uuid) -> sqlx::Result<Option<ProviderRow>> {
    sqlx::query_as!(
        ProviderRow,
        r#"
        SELECT p.id, p.name, p.kind, p.base_url, p.api_key_enc, p.api_key_hint, p.enabled,
               p.last_test_at, p.last_test_ok, p.last_test_latency_ms, p.last_test_message,
               p.created_at, p.updated_at,
               (SELECT count(*) FROM channel_routes r WHERE r.provider_id = p.id) AS "route_count!"
        FROM providers p
        WHERE p.id = $1
        "#,
        id
    )
    .fetch_optional(db)
    .await
}

pub struct NewProvider<'a> {
    pub id: Uuid,
    pub name: &'a str,
    pub kind: &'a str,
    pub base_url: Option<&'a str>,
    pub api_key_enc: &'a [u8],
    pub api_key_hint: &'a str,
    pub enabled: bool,
}

pub async fn insert(db: &PgPool, provider: &NewProvider<'_>) -> sqlx::Result<()> {
    sqlx::query!(
        r#"
        INSERT INTO providers (id, name, kind, base_url, api_key_enc, api_key_hint, enabled)
        VALUES ($1, $2, $3, $4, $5, $6, $7)
        "#,
        provider.id,
        provider.name,
        provider.kind,
        provider.base_url,
        provider.api_key_enc,
        provider.api_key_hint,
        provider.enabled
    )
    .execute(db)
    .await?;
    Ok(())
}

pub struct ProviderUpdate<'a> {
    pub name: &'a str,
    pub kind: &'a str,
    pub base_url: Option<&'a str>,
    pub enabled: bool,
    /// A new sealed key and its display hint. `None` keeps the stored key.
    pub api_key: Option<(&'a [u8], &'a str)>,
}

/// Returns `false` when there is no such provider.
pub async fn update(db: &PgPool, id: Uuid, update: &ProviderUpdate<'_>) -> sqlx::Result<bool> {
    let (api_key_enc, api_key_hint) = update.api_key.unzip();
    let result = sqlx::query!(
        r#"
        UPDATE providers
        SET name = $2,
            kind = $3,
            base_url = $4,
            enabled = $5,
            api_key_enc = COALESCE($6, api_key_enc),
            api_key_hint = COALESCE($7, api_key_hint),
            updated_at = now()
        WHERE id = $1
        "#,
        id,
        update.name,
        update.kind,
        update.base_url,
        update.enabled,
        api_key_enc,
        api_key_hint
    )
    .execute(db)
    .await?;
    Ok(result.rows_affected() > 0)
}

/// Returns `false` when there is no such provider. Fails with a foreign-key
/// violation while any channel route still uses it.
pub async fn delete(db: &PgPool, id: Uuid) -> sqlx::Result<bool> {
    let result = sqlx::query!("DELETE FROM providers WHERE id = $1", id).execute(db).await?;
    Ok(result.rows_affected() > 0)
}

/// Stores the outcome of a connection test. Touches none of the columns that
/// trigger a configuration reload.
pub async fn record_test(db: &PgPool, id: Uuid, ok: bool, latency_ms: i32, message: &str) -> sqlx::Result<()> {
    sqlx::query!(
        r#"
        UPDATE providers
        SET last_test_at = now(), last_test_ok = $2, last_test_latency_ms = $3, last_test_message = $4
        WHERE id = $1
        "#,
        id,
        ok,
        latency_ms,
        message
    )
    .execute(db)
    .await?;
    Ok(())
}
