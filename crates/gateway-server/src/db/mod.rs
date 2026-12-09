//! PostgreSQL access. Every query here is checked against the schema at
//! compile time (`sqlx::query!` / `query_as!`), using a live database when
//! `DATABASE_URL` is set and the committed `.sqlx/` metadata otherwise.

pub mod channels;
pub mod logs;
pub mod providers;
pub mod stats;

use std::str::FromStr;
use std::time::Duration;

use anyhow::Context;
use sqlx::PgPool;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

use crate::config::Config;

/// The embedded schema migrations, applied at startup unless
/// `RUN_MIGRATIONS=false`.
pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("../../migrations");

pub async fn connect(config: &Config) -> anyhow::Result<PgPool> {
    let options = PgConnectOptions::from_str(config.database_url.expose())
        .context("DATABASE_URL is not a valid PostgreSQL connection string")?
        .application_name("aidigest");

    PgPoolOptions::new()
        .max_connections(config.db_max_connections)
        .min_connections(1)
        .acquire_timeout(Duration::from_secs(10))
        .idle_timeout(Duration::from_secs(600))
        .connect_with(options)
        .await
        .context("could not connect to PostgreSQL")
}

/// The name of the constraint a statement violated, if that is why it failed.
pub fn violated_constraint(error: &sqlx::Error) -> Option<&str> {
    error.as_database_error().and_then(|database| database.constraint())
}

pub fn is_unique_violation(error: &sqlx::Error) -> bool {
    error.as_database_error().is_some_and(|database| database.is_unique_violation())
}

/// Whether a statement failed because of a foreign key, in either direction:
/// a row that refers to nothing (23503), or a row that is still referred to.
/// PostgreSQL 18 reports the latter under `ON DELETE RESTRICT` with a code of
/// its own (23001, `restrict_violation`); earlier versions use 23503 for both.
pub fn is_foreign_key_violation(error: &sqlx::Error) -> bool {
    error
        .as_database_error()
        .and_then(|database| database.code())
        .is_some_and(|code| matches!(code.as_ref(), "23503" | "23001"))
}

/// Whether retrying the same statement later could succeed: the connection or
/// the server had a problem, as opposed to the statement or its data.
pub fn is_transient(error: &sqlx::Error) -> bool {
    match error {
        sqlx::Error::Io(_) | sqlx::Error::PoolTimedOut | sqlx::Error::PoolClosed | sqlx::Error::WorkerCrashed => true,
        sqlx::Error::Database(database) => database.code().is_some_and(|code| {
            // 08 connection exception, 40 transaction rollback, 53 insufficient
            // resources, 57 operator intervention (shutdown, cancel).
            ["08", "40", "53", "57"].iter().any(|class| code.starts_with(class))
        }),
        _ => false,
    }
}

/// Escapes `%`, `_` and `\` so that user input is matched literally by
/// `LIKE` / `ILIKE`, and wraps it for a substring match.
pub fn contains_pattern(needle: &str) -> String {
    let mut pattern = String::with_capacity(needle.len() + 2);
    pattern.push('%');
    for character in needle.chars() {
        if matches!(character, '%' | '_' | '\\') {
            pattern.push('\\');
        }
        pattern.push(character);
    }
    pattern.push('%');
    pattern
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn like_wildcards_in_user_input_are_matched_literally() {
        assert_eq!(contains_pattern("gpt"), "%gpt%");
        assert_eq!(contains_pattern("100%_done\\"), "%100\\%\\_done\\\\%");
    }
}
