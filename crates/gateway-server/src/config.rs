//! Configuration, read once from the environment at startup.
//!
//! Parsing goes through a lookup function rather than `std::env` directly, so
//! the rules below can be unit-tested without mutating process state.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::str::FromStr;
use std::time::Duration;

use anyhow::{Context, bail};
use gateway_core::{BreakerPolicy, Secret};

/// Shorter admin tokens are refused: the token is the only credential guarding
/// every provider key in the vault.
pub const MIN_ADMIN_TOKEN_LEN: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogFormat {
    Pretty,
    Json,
}

#[derive(Clone, Debug)]
pub struct TlsFiles {
    pub cert_path: PathBuf,
    pub key_path: PathBuf,
}

/// Tuning for the audit-log pipeline.
#[derive(Clone, Copy, Debug)]
pub struct LogPipeline {
    /// Events that may wait for the writer. When full, new events are dropped
    /// (and counted) rather than slowing a request down.
    pub queue_capacity: usize,
    pub batch_size: usize,
    pub flush_interval: Duration,
    /// Request/response bodies larger than this are stored as a truncated
    /// preview instead of in full.
    pub max_body_bytes: usize,
    /// `None` keeps logs forever.
    pub retention: Option<Duration>,
}

#[derive(Clone, Debug)]
pub enum CorsOrigins {
    /// No CORS headers: only same-origin and non-browser clients can call `/v1`.
    None,
    Any,
    List(Vec<String>),
}

#[derive(Clone, Debug)]
pub struct Config {
    pub database_url: Secret,
    /// The encoded 32-byte key that seals provider credentials.
    pub master_key: Secret,
    pub admin_token: Secret,
    pub bind_addr: SocketAddr,
    pub tls: Option<TlsFiles>,
    pub db_max_connections: u32,
    pub run_migrations: bool,
    pub log: LogPipeline,
    pub log_format: LogFormat,
    pub upstream_connect_timeout: Duration,
    pub upstream_pool_idle_timeout: Duration,
    /// Silence on a client stream longer than this gets an SSE comment, so
    /// that idle-connection timers in proxies do not cut a slow answer.
    pub sse_keep_alive: Duration,
    pub max_request_body_bytes: usize,
    pub cors: CorsOrigins,
    pub breaker: BreakerPolicy,
    /// Take the client address from the last `X-Forwarded-For` entry and the
    /// scheme from `X-Forwarded-Proto`. Only safe when every request arrives
    /// through a proxy that appends the address it saw; a client that can
    /// reach the gateway directly can then claim any address.
    pub trust_proxy_headers: bool,
    /// Force the `Secure` cookie attribute on or off. `None` decides per
    /// request from the connection.
    pub cookie_secure: Option<bool>,
    pub session_ttl: Duration,
    /// Add `x-aidigest-provider` / `-model` / `-attempts` to proxied responses.
    pub expose_routing_headers: bool,
    pub shutdown_grace: Duration,
}

impl Config {
    pub fn from_env() -> anyhow::Result<Self> {
        Self::from_lookup(|name| std::env::var(name).ok())
    }

    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> anyhow::Result<Self> {
        let env = Env(&lookup);

        let admin_token = env.required("ADMIN_TOKEN")?;
        if admin_token.chars().count() < MIN_ADMIN_TOKEN_LEN {
            bail!(
                "ADMIN_TOKEN must be at least {MIN_ADMIN_TOKEN_LEN} characters; generate one with `openssl rand -hex 24`"
            );
        }

        let tls = match (env.optional("TLS_CERT_PATH"), env.optional("TLS_KEY_PATH")) {
            (Some(cert), Some(key)) => Some(TlsFiles { cert_path: cert.into(), key_path: key.into() }),
            (None, None) => None,
            _ => bail!("TLS_CERT_PATH and TLS_KEY_PATH must be set together"),
        };

        let retention_days: u64 = env.parse("LOG_RETENTION_DAYS", 30)?;
        let log = LogPipeline {
            queue_capacity: env.parse_in("LOG_QUEUE_CAPACITY", 8192, 16..=1_000_000)?,
            batch_size: env.parse_in("LOG_BATCH_SIZE", 100, 1..=5_000)?,
            flush_interval: Duration::from_millis(env.parse_in("LOG_FLUSH_INTERVAL_MS", 500, 10..=60_000)?),
            max_body_bytes: env.parse_in("LOG_MAX_BODY_BYTES", 256 * 1024, 1024..=64 * 1024 * 1024)?,
            retention: (retention_days > 0).then(|| Duration::from_secs(retention_days.saturating_mul(86_400))),
        };

        let cors = match env.optional("CORS_ALLOWED_ORIGINS") {
            None => CorsOrigins::None,
            Some(value) if value == "*" => CorsOrigins::Any,
            Some(value) => {
                let origins: Vec<String> =
                    value.split(',').map(|origin| origin.trim().trim_end_matches('/').to_owned()).collect();
                if origins.iter().any(|origin| !(origin.starts_with("http://") || origin.starts_with("https://"))) {
                    bail!("CORS_ALLOWED_ORIGINS must be `*` or a comma-separated list of http(s) origins");
                }
                CorsOrigins::List(origins)
            }
        };

        let log_format = match env.optional("LOG_FORMAT").as_deref() {
            None | Some("pretty") => LogFormat::Pretty,
            Some("json") => LogFormat::Json,
            Some(other) => bail!("LOG_FORMAT must be `pretty` or `json`, not `{other}`"),
        };

        Ok(Self {
            database_url: Secret::new(env.required("DATABASE_URL")?),
            master_key: Secret::new(env.required("MASTER_KEY")?),
            admin_token: Secret::new(admin_token),
            // Loopback by default: the dashboard and the admin API share the
            // port, and exposing them is a decision for the operator.
            bind_addr: env.parse("BIND_ADDR", SocketAddr::from(([127, 0, 0, 1], 8787)))?,
            tls,
            db_max_connections: env.parse_in("DB_MAX_CONNECTIONS", 10, 2..=500)?,
            run_migrations: env.parse("RUN_MIGRATIONS", true)?,
            log,
            log_format,
            upstream_connect_timeout: Duration::from_millis(env.parse_in(
                "UPSTREAM_CONNECT_TIMEOUT_MS",
                10_000,
                100..=120_000,
            )?),
            upstream_pool_idle_timeout: Duration::from_secs(env.parse_in(
                "UPSTREAM_POOL_IDLE_TIMEOUT_SECS",
                90,
                1..=3_600,
            )?),
            sse_keep_alive: Duration::from_secs(env.parse_in("SSE_KEEP_ALIVE_SECS", 15, 1..=300)?),
            max_request_body_bytes: env.parse_in(
                "MAX_REQUEST_BODY_BYTES",
                32 * 1024 * 1024,
                1024..=1024 * 1024 * 1024,
            )?,
            cors,
            breaker: BreakerPolicy {
                failure_threshold: env.parse_in("BREAKER_FAILURE_THRESHOLD", 3, 0..=1_000)?,
                cooldown: Duration::from_millis(env.parse_in("BREAKER_COOLDOWN_MS", 30_000, 0..=3_600_000)?),
            },
            trust_proxy_headers: env.parse("TRUST_PROXY_HEADERS", false)?,
            cookie_secure: env
                .optional("ADMIN_COOKIE_SECURE")
                .map(|value| parse_bool("ADMIN_COOKIE_SECURE", &value))
                .transpose()?,
            session_ttl: Duration::from_secs(env.parse_in("ADMIN_SESSION_TTL_SECS", 12 * 3600, 60..=30 * 86_400)?),
            expose_routing_headers: env.parse("EXPOSE_ROUTING_HEADERS", true)?,
            shutdown_grace: Duration::from_secs(env.parse_in("SHUTDOWN_GRACE_SECS", 30, 0..=600)?),
        })
    }
}

struct Env<'a>(&'a dyn Fn(&str) -> Option<String>);

impl Env<'_> {
    /// A variable that is set to something other than whitespace.
    fn optional(&self, name: &str) -> Option<String> {
        (self.0)(name).map(|value| value.trim().to_owned()).filter(|value| !value.is_empty())
    }

    fn required(&self, name: &str) -> anyhow::Result<String> {
        self.optional(name).with_context(|| format!("{name} is required but not set"))
    }

    fn parse<T: EnvValue>(&self, name: &str, default: T) -> anyhow::Result<T> {
        match self.optional(name) {
            Some(value) => T::parse_env(name, &value),
            None => Ok(default),
        }
    }

    fn parse_in<T>(&self, name: &str, default: T, range: std::ops::RangeInclusive<T>) -> anyhow::Result<T>
    where
        T: EnvValue + PartialOrd + std::fmt::Display,
    {
        let value = self.parse(name, default)?;
        if !range.contains(&value) {
            bail!("{name} must be between {} and {}, not {value}", range.start(), range.end());
        }
        Ok(value)
    }
}

trait EnvValue: Sized {
    fn parse_env(name: &str, value: &str) -> anyhow::Result<Self>;
}

macro_rules! env_value_from_str {
    ($($ty:ty => $what:literal),* $(,)?) => {$(
        impl EnvValue for $ty {
            fn parse_env(name: &str, value: &str) -> anyhow::Result<Self> {
                <$ty>::from_str(value).map_err(|_| anyhow::anyhow!("{name} must be {}, not `{value}`", $what))
            }
        }
    )*};
}

env_value_from_str! {
    u32 => "a whole number",
    u64 => "a whole number",
    usize => "a whole number",
    SocketAddr => "a socket address such as 127.0.0.1:8787",
}

impl EnvValue for bool {
    fn parse_env(name: &str, value: &str) -> anyhow::Result<Self> {
        parse_bool(name, value)
    }
}

fn parse_bool(name: &str, value: &str) -> anyhow::Result<bool> {
    match value.to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Ok(true),
        "0" | "false" | "no" | "off" => Ok(false),
        _ => bail!("{name} must be true or false, not `{value}`"),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn config(pairs: &[(&str, &str)]) -> anyhow::Result<Config> {
        let mut vars: HashMap<String, String> = HashMap::from([
            ("DATABASE_URL".to_owned(), "postgres://localhost/aidigest".to_owned()),
            ("MASTER_KEY".to_owned(), "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=".to_owned()),
            ("ADMIN_TOKEN".to_owned(), "a-sufficiently-long-token".to_owned()),
        ]);
        for (name, value) in pairs {
            vars.insert((*name).to_owned(), (*value).to_owned());
        }
        Config::from_lookup(|name| vars.get(name).cloned())
    }

    fn error(pairs: &[(&str, &str)]) -> String {
        config(pairs).unwrap_err().to_string()
    }

    #[test]
    fn defaults_match_the_documented_batching_behaviour() {
        let config = config(&[]).unwrap();
        assert_eq!(config.bind_addr, SocketAddr::from(([127, 0, 0, 1], 8787)), "loopback unless told otherwise");
        assert_eq!(config.log.batch_size, 100);
        assert_eq!(config.log.flush_interval, Duration::from_millis(500));
        assert_eq!(config.log.retention, Some(Duration::from_secs(30 * 86_400)));
        assert_eq!(config.breaker, BreakerPolicy::default());
        assert!(matches!(config.cors, CorsOrigins::None));
        assert!(config.tls.is_none());
        assert!(config.run_migrations);
        assert!(!config.trust_proxy_headers);
        assert_eq!(config.cookie_secure, None);
    }

    #[test]
    fn the_three_secrets_are_required() {
        for name in ["DATABASE_URL", "MASTER_KEY", "ADMIN_TOKEN"] {
            assert!(error(&[(name, "")]).contains(name), "{name}");
            assert!(error(&[(name, "   ")]).contains(name), "{name}: whitespace is not a value");
        }
    }

    #[test]
    fn a_short_admin_token_is_refused() {
        assert!(error(&[("ADMIN_TOKEN", "hunter2")]).contains("at least 16"));
    }

    #[test]
    fn secrets_do_not_appear_in_debug_output() {
        let config = config(&[]).unwrap();
        let debug = format!("{config:?}");
        assert!(!debug.contains("a-sufficiently-long-token"));
        assert!(!debug.contains("postgres://"));
    }

    #[test]
    fn values_are_parsed_and_range_checked() {
        let config = config(&[
            ("BIND_ADDR", "127.0.0.1:9000"),
            ("LOG_BATCH_SIZE", "250"),
            ("LOG_FLUSH_INTERVAL_MS", "50"),
            ("LOG_RETENTION_DAYS", "0"),
            ("TRUST_PROXY_HEADERS", "yes"),
            ("ADMIN_COOKIE_SECURE", "false"),
            ("BREAKER_FAILURE_THRESHOLD", "0"),
        ])
        .unwrap();
        assert_eq!(config.bind_addr.port(), 9000);
        assert_eq!(config.log.batch_size, 250);
        assert_eq!(config.log.flush_interval, Duration::from_millis(50));
        assert_eq!(config.log.retention, None, "zero days keeps logs forever");
        assert!(config.trust_proxy_headers);
        assert_eq!(config.cookie_secure, Some(false));
        assert_eq!(config.breaker.failure_threshold, 0);

        assert!(error(&[("LOG_BATCH_SIZE", "0")]).contains("between 1 and 5000"));
        assert!(error(&[("LOG_BATCH_SIZE", "many")]).contains("whole number"));
        assert!(error(&[("BIND_ADDR", "localhost")]).contains("socket address"));
        assert!(error(&[("RUN_MIGRATIONS", "maybe")]).contains("true or false"));
        assert!(error(&[("LOG_FORMAT", "xml")]).contains("LOG_FORMAT"));
    }

    #[test]
    fn tls_needs_both_files() {
        assert!(error(&[("TLS_CERT_PATH", "/tls/cert.pem")]).contains("together"));
        let config = config(&[("TLS_CERT_PATH", "/tls/cert.pem"), ("TLS_KEY_PATH", "/tls/key.pem")]).unwrap();
        assert_eq!(config.tls.unwrap().key_path, PathBuf::from("/tls/key.pem"));
    }

    #[test]
    fn cors_origins_are_a_wildcard_or_a_list() {
        assert!(matches!(config(&[("CORS_ALLOWED_ORIGINS", "*")]).unwrap().cors, CorsOrigins::Any));
        match config(&[("CORS_ALLOWED_ORIGINS", "https://app.example.com/, http://localhost:5173")]).unwrap().cors {
            CorsOrigins::List(origins) => assert_eq!(origins, ["https://app.example.com", "http://localhost:5173"]),
            other => panic!("expected a list, got {other:?}"),
        }
        assert!(error(&[("CORS_ALLOWED_ORIGINS", "app.example.com")]).contains("http(s) origins"));
    }
}
