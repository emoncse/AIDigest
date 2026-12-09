//! Admin authentication.
//!
//! There is one operator credential, `ADMIN_TOKEN`. It can be presented two
//! ways:
//!
//! * `Authorization: Bearer <token>` on every request — for scripts.
//! * Once, to `POST /api/admin/auth/login`, which answers with a session
//!   cookie — for the dashboard, so the token itself never has to be kept in
//!   browser storage where a script could read it.
//!
//! Sessions are stateless: the cookie is `v1.<expiry>.<nonce>.<mac>`, signed
//! with a key derived from the admin token. Any instance holding the same
//! token accepts it, and changing the token invalidates every session at once.
//! Logging out revokes the cookie on the instance that handled the logout
//! until that instance restarts; that list is deliberately not shared, so a
//! copied cookie remains usable elsewhere until it expires.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr};
use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::{Request, State};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use gateway_core::crypto::secrets_match;
use hmac::{Hmac, KeyInit, Mac};
use http::header::{AUTHORIZATION, COOKIE, HOST, ORIGIN, SET_COOKIE};
use http::{HeaderMap, HeaderValue, Method, StatusCode};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use sha2::Sha256;

use super::extract::ApiJson;
use crate::error::{ApiError, ApiResult};
use crate::net::{Client, header_text};
use crate::state::AppState;

pub const SESSION_COOKIE: &str = "aidigest_session";
/// The cookie is only ever sent to the admin API.
const COOKIE_PATH: &str = "/api/admin";
const TOKEN_VERSION: &str = "v1";
const KEY_CONTEXT: &[u8] = b"aidigest admin session signing key v1";

/// Failed logins allowed per address within [`LOGIN_WINDOW`].
const MAX_LOGIN_FAILURES: u32 = 8;
const LOGIN_WINDOW: Duration = Duration::from_secs(5 * 60);
/// Bound on tracked addresses, so that a flood of sources cannot grow the map.
const MAX_TRACKED_ADDRESSES: usize = 20_000;

type HmacSha256 = Hmac<Sha256>;

/// Issues and verifies session cookies.
pub struct Sessions {
    key: [u8; 32],
    ttl: Duration,
    /// Nonces of sessions that logged out, with their expiry.
    revoked: Mutex<HashMap<String, i64>>,
}

impl Sessions {
    pub fn new(admin_token: &str, ttl: Duration) -> Self {
        // HMAC accepts keys of any length, so this cannot fail; the fallback
        // only exists to keep a panic out of the type's constructor.
        let key = HmacSha256::new_from_slice(admin_token.as_bytes())
            .map(|mut mac| {
                mac.update(KEY_CONTEXT);
                mac.finalize().into_bytes().into()
            })
            .unwrap_or([0_u8; 32]);
        Self { key, ttl, revoked: Mutex::new(HashMap::new()) }
    }

    pub fn ttl(&self) -> Duration {
        self.ttl
    }

    /// A new session token and the moment it expires.
    pub fn issue(&self) -> ApiResult<(String, DateTime<Utc>)> {
        let mut nonce = [0_u8; 16];
        getrandom::fill(&mut nonce).map_err(|error| {
            tracing::error!(%error, "the system random number generator failed");
            ApiError::internal()
        })?;
        // Whole seconds, because that is what the token carries: the expiry
        // reported now and the one read back from the cookie must agree.
        let expiry = (Utc::now() + self.ttl).timestamp();
        let expires_at = DateTime::from_timestamp(expiry, 0).ok_or_else(ApiError::internal)?;
        let payload = format!("{TOKEN_VERSION}.{expiry}.{}", hex::encode(nonce));
        let signature = hex::encode(self.sign(&payload));
        Ok((format!("{payload}.{signature}"), expires_at))
    }

    /// The expiry of `token`, if it is authentic, unexpired and not revoked.
    pub fn verify(&self, token: &str) -> Option<DateTime<Utc>> {
        let (payload, signature) = token.rsplit_once('.')?;
        let signature = hex::decode(signature).ok()?;
        let mut mac = HmacSha256::new_from_slice(&self.key).ok()?;
        mac.update(payload.as_bytes());
        // Constant-time comparison.
        mac.verify_slice(&signature).ok()?;

        let mut fields = payload.split('.');
        let (version, expiry, nonce) = (fields.next()?, fields.next()?, fields.next()?);
        if version != TOKEN_VERSION || fields.next().is_some() {
            return None;
        }
        let expiry: i64 = expiry.parse().ok()?;
        if expiry <= Utc::now().timestamp() || self.revoked.lock().contains_key(nonce) {
            return None;
        }
        DateTime::from_timestamp(expiry, 0)
    }

    /// Makes an authentic token unusable on this instance.
    pub fn revoke(&self, token: &str) {
        if self.verify(token).is_none() {
            return;
        }
        let mut fields = token.split('.');
        let (Some(_), Some(expiry), Some(nonce)) = (fields.next(), fields.next(), fields.next()) else {
            return;
        };
        let now = Utc::now().timestamp();
        let mut revoked = self.revoked.lock();
        revoked.retain(|_, expires_at| *expires_at > now);
        revoked.insert(nonce.to_owned(), expiry.parse().unwrap_or(i64::MAX));
    }

    fn sign(&self, payload: &str) -> [u8; 32] {
        HmacSha256::new_from_slice(&self.key)
            .map(|mut mac| {
                mac.update(payload.as_bytes());
                mac.finalize().into_bytes().into()
            })
            .unwrap_or([0_u8; 32])
    }
}

/// Slows down guessing of the admin token.
#[derive(Default)]
pub struct LoginLimiter {
    failures: Mutex<HashMap<IpAddr, Window>>,
}

struct Window {
    started: Instant,
    failures: u32,
}

impl LoginLimiter {
    /// `Err(seconds)` when the address has used up its attempts.
    pub fn check(&self, address: IpAddr) -> Result<(), u64> {
        let failures = self.failures.lock();
        match failures.get(&address) {
            Some(window) if window.failures >= MAX_LOGIN_FAILURES => {
                match LOGIN_WINDOW.checked_sub(window.started.elapsed()) {
                    Some(remaining) => Err(remaining.as_secs().max(1)),
                    None => Ok(()),
                }
            }
            _ => Ok(()),
        }
    }

    pub fn record_failure(&self, address: IpAddr) {
        let mut failures = self.failures.lock();
        if failures.len() >= MAX_TRACKED_ADDRESSES {
            failures.retain(|_, window| window.started.elapsed() < LOGIN_WINDOW);
            if failures.len() >= MAX_TRACKED_ADDRESSES {
                // Still full of live windows: under that kind of flood the
                // map is no longer telling attackers apart anyway.
                failures.clear();
            }
        }
        let window = failures.entry(address).or_insert(Window { started: Instant::now(), failures: 0 });
        if window.started.elapsed() >= LOGIN_WINDOW {
            *window = Window { started: Instant::now(), failures: 0 };
        }
        window.failures += 1;
    }

    pub fn record_success(&self, address: IpAddr) {
        self.failures.lock().remove(&address);
    }
}

// ---------------------------------------------------------------------------
// Request authentication
// ---------------------------------------------------------------------------

fn bearer_token(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = value.split_once(' ')?;
    scheme.eq_ignore_ascii_case("bearer").then(|| token.trim()).filter(|token| !token.is_empty())
}

fn session_cookie(headers: &HeaderMap) -> Option<&str> {
    headers
        .get_all(COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find_map(|(name, value)| (name == SESSION_COOKIE).then_some(value))
}

/// How a request proved it comes from the operator.
enum Credential {
    Token,
    Session(DateTime<Utc>),
}

fn credential(state: &AppState, headers: &HeaderMap) -> Option<Credential> {
    if let Some(token) = bearer_token(headers) {
        return secrets_match(token, state.config.admin_token.expose()).then_some(Credential::Token);
    }
    session_cookie(headers).and_then(|cookie| state.sessions.verify(cookie)).map(Credential::Session)
}

/// Cross-site request forgery check for cookie-authenticated writes.
///
/// `SameSite=Strict` already keeps the cookie off cross-site requests in
/// current browsers; this is the second line of defence. A browser always
/// sends `Origin` on a cross-origin write, so a request whose `Origin` names a
/// different host than the one it was sent to is refused. Requests without an
/// `Origin` do not come from a page and are let through.
fn same_origin(headers: &HeaderMap, trust_proxy_headers: bool) -> bool {
    let Some(origin) = header_text(headers, ORIGIN.as_str()) else {
        return !matches!(header_text(headers, "sec-fetch-site"), Some("cross-site" | "same-site"));
    };
    let origin_host = origin.split_once("://").map_or(origin, |(_, host)| host);
    let forwarded_host = trust_proxy_headers.then(|| header_text(headers, "x-forwarded-host")).flatten();
    [forwarded_host, header_text(headers, HOST.as_str())]
        .into_iter()
        .flatten()
        .any(|host| host.eq_ignore_ascii_case(origin_host))
}

/// Middleware guarding every admin route except the `auth/*` endpoints.
pub async fn require_admin(State(state): State<AppState>, request: Request, next: Next) -> Response {
    let headers = request.headers();
    match credential(&state, headers) {
        None => ApiError::unauthorized("admin_auth_required", "Sign in with the admin token to use this API.")
            .into_response(),
        Some(Credential::Session(_))
            if !matches!(*request.method(), Method::GET | Method::HEAD | Method::OPTIONS)
                && !same_origin(headers, state.config.trust_proxy_headers) =>
        {
            ApiError::forbidden(
                "cross_origin_request",
                "The request's Origin does not match the host it was sent to. Behind a reverse proxy, forward the \
                 original Host header (or X-Forwarded-Host with TRUST_PROXY_HEADERS=true).",
            )
            .into_response()
        }
        Some(_) => next.run(request).await,
    }
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub struct LoginRequest {
    token: String,
}

#[derive(Serialize)]
pub struct SessionStatus {
    authenticated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    expires_at: Option<DateTime<Utc>>,
}

fn cookie_header(state: &AppState, client: Client, value: &str, max_age_secs: u64) -> ApiResult<HeaderValue> {
    let secure = state.config.cookie_secure.unwrap_or(client.secure);
    let mut cookie =
        format!("{SESSION_COOKIE}={value}; Path={COOKIE_PATH}; HttpOnly; SameSite=Strict; Max-Age={max_age_secs}");
    if secure {
        cookie.push_str("; Secure");
    }
    HeaderValue::from_str(&cookie).map_err(|_| ApiError::internal())
}

pub async fn login(
    State(state): State<AppState>,
    client: Client,
    ApiJson(body): ApiJson<LoginRequest>,
) -> ApiResult<Response> {
    // Requests whose address is unknown share one bucket.
    let address = client.ip.unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED));
    if let Err(retry_after) = state.login_limiter.check(address) {
        return Err(ApiError::too_many_requests("Too many failed sign-in attempts. Try again later.", retry_after));
    }
    if !secrets_match(body.token.trim(), state.config.admin_token.expose()) {
        state.login_limiter.record_failure(address);
        tracing::warn!(client = client.ip.map(tracing::field::display), "failed admin sign-in");
        return Err(ApiError::unauthorized("invalid_admin_token", "That is not the admin token."));
    }
    state.login_limiter.record_success(address);

    let (token, expires_at) = state.sessions.issue()?;
    let cookie = cookie_header(&state, client, &token, state.sessions.ttl().as_secs())?;
    tracing::info!(client = client.ip.map(tracing::field::display), "admin signed in");
    Ok(([(SET_COOKIE, cookie)], Json(SessionStatus { authenticated: true, expires_at: Some(expires_at) }))
        .into_response())
}

pub async fn logout(State(state): State<AppState>, client: Client, headers: HeaderMap) -> ApiResult<Response> {
    if let Some(cookie) = session_cookie(&headers) {
        state.sessions.revoke(cookie);
    }
    let cleared = cookie_header(&state, client, "", 0)?;
    Ok((StatusCode::OK, [(SET_COOKIE, cleared)], Json(SessionStatus { authenticated: false, expires_at: None }))
        .into_response())
}

/// Always 200, so the dashboard can ask "am I signed in?" without provoking
/// an error.
pub async fn session(State(state): State<AppState>, headers: HeaderMap) -> Json<SessionStatus> {
    Json(match credential(&state, &headers) {
        Some(Credential::Session(expires_at)) => SessionStatus { authenticated: true, expires_at: Some(expires_at) },
        Some(Credential::Token) => SessionStatus { authenticated: true, expires_at: None },
        None => SessionStatus { authenticated: false, expires_at: None },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sessions() -> Sessions {
        Sessions::new("correct horse battery staple", Duration::from_secs(3600))
    }

    fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut headers = HeaderMap::new();
        for (name, value) in pairs {
            headers.append(http::HeaderName::try_from(*name).unwrap(), HeaderValue::from_str(value).unwrap());
        }
        headers
    }

    #[test]
    fn an_issued_session_verifies_until_it_is_revoked() {
        let sessions = sessions();
        let (token, expires_at) = sessions.issue().unwrap();
        assert_eq!(sessions.verify(&token), Some(expires_at), "sign-in and the cookie report the same expiry");

        sessions.revoke(&token);
        assert!(sessions.verify(&token).is_none());
    }

    #[test]
    fn tampering_with_any_part_invalidates_the_session() {
        let sessions = sessions();
        let (token, _) = sessions.issue().unwrap();
        let fields: Vec<&str> = token.split('.').collect();

        let later = format!("{}.{}.{}.{}", fields[0], i64::MAX, fields[2], fields[3]);
        assert!(sessions.verify(&later).is_none(), "extended expiry");
        let other_nonce = format!("{}.{}.{}.{}", fields[0], fields[1], "00".repeat(16), fields[3]);
        assert!(sessions.verify(&other_nonce).is_none(), "swapped nonce");
        assert!(sessions.verify(&token[..token.len() - 2]).is_none(), "truncated signature");
        assert!(sessions.verify("").is_none());
        assert!(sessions.verify("v1.1.2").is_none());
    }

    #[test]
    fn sessions_do_not_survive_a_token_change_or_their_expiry() {
        let (token, _) = sessions().issue().unwrap();
        let rotated = Sessions::new("a different admin token", Duration::from_secs(3600));
        assert!(rotated.verify(&token).is_none());

        let expired = Sessions::new("correct horse battery staple", Duration::ZERO);
        let (token, _) = expired.issue().unwrap();
        assert!(expired.verify(&token).is_none());
    }

    #[test]
    fn the_limiter_locks_an_address_out_after_repeated_failures() {
        let limiter = LoginLimiter::default();
        let attacker: IpAddr = "198.51.100.1".parse().unwrap();
        let bystander: IpAddr = "198.51.100.2".parse().unwrap();

        for _ in 0..MAX_LOGIN_FAILURES {
            assert!(limiter.check(attacker).is_ok());
            limiter.record_failure(attacker);
        }
        let retry_after = limiter.check(attacker).unwrap_err();
        assert!((1..=LOGIN_WINDOW.as_secs()).contains(&retry_after));
        assert!(limiter.check(bystander).is_ok());

        limiter.record_success(attacker);
        assert!(limiter.check(attacker).is_ok());
    }

    #[test]
    fn credentials_are_read_from_the_usual_places() {
        assert_eq!(bearer_token(&headers(&[("authorization", "Bearer abc")])), Some("abc"));
        assert_eq!(bearer_token(&headers(&[("authorization", "bearer  abc ")])), Some("abc"));
        assert_eq!(bearer_token(&headers(&[("authorization", "Basic abc")])), None);
        assert_eq!(bearer_token(&headers(&[("authorization", "Bearer ")])), None);

        let cookies = headers(&[("cookie", "theme=dark; aidigest_session=v1.2.3.4; other=1")]);
        assert_eq!(session_cookie(&cookies), Some("v1.2.3.4"));
        assert_eq!(session_cookie(&headers(&[("cookie", "not_aidigest_session=x")])), None);
    }

    #[test]
    fn cross_origin_writes_are_recognised() {
        let same = headers(&[("origin", "https://gateway.example.com"), ("host", "gateway.example.com")]);
        assert!(same_origin(&same, false));
        let with_port = headers(&[("origin", "http://localhost:5173"), ("host", "localhost:5173")]);
        assert!(same_origin(&with_port, false));

        let cross = headers(&[("origin", "https://evil.example"), ("host", "gateway.example.com")]);
        assert!(!same_origin(&cross, false));
        let null_origin = headers(&[("origin", "null"), ("host", "gateway.example.com")]);
        assert!(!same_origin(&null_origin, false));

        // No Origin at all: a script or curl, unless the browser says otherwise.
        assert!(same_origin(&headers(&[("host", "gateway.example.com")]), false));
        assert!(!same_origin(&headers(&[("host", "gateway.example.com"), ("sec-fetch-site", "cross-site")]), false));

        // A proxy that rewrites Host has to pass the original along, and be trusted.
        let proxied = headers(&[
            ("origin", "https://gateway.example.com"),
            ("host", "127.0.0.1:8787"),
            ("x-forwarded-host", "gateway.example.com"),
        ]);
        assert!(!same_origin(&proxied, false));
        assert!(same_origin(&proxied, true));
    }
}
