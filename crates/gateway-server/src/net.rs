//! Facts about the connection a request arrived on.

use std::net::{IpAddr, SocketAddr};

use axum::extract::FromRequestParts;
use http::HeaderMap;
use http::request::Parts;

use crate::error::ApiError;
use crate::state::AppState;

/// Inserted into every request's extensions by the accept loop.
#[derive(Clone, Copy, Debug)]
pub struct ConnectionInfo {
    pub peer: SocketAddr,
    /// Whether this process terminated TLS for the connection.
    pub tls: bool,
}

/// Who is calling, as far as the gateway can tell.
#[derive(Clone, Copy, Debug)]
pub struct Client {
    pub ip: Option<IpAddr>,
    /// Whether the client reached the gateway over HTTPS, directly or through
    /// a trusted proxy.
    pub secure: bool,
}

impl Client {
    pub fn of(parts: &Parts, trust_proxy_headers: bool) -> Self {
        let connection = parts.extensions.get::<ConnectionInfo>();
        let forwarded = trust_proxy_headers.then_some(&parts.headers);

        let ip = forwarded.and_then(forwarded_for).or_else(|| connection.map(|info| info.peer.ip()));
        let secure = connection.is_some_and(|info| info.tls)
            || forwarded.is_some_and(|headers| header_text(headers, "x-forwarded-proto") == Some("https"));
        Self { ip, secure }
    }
}

impl FromRequestParts<AppState> for Client {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        Ok(Self::of(parts, state.config.trust_proxy_headers))
    }
}

/// The address the nearest proxy saw: the *last* `X-Forwarded-For` entry.
///
/// Earlier entries are whatever the caller chose to send. Rate limiting keys
/// on this value, so it has to be the one entry a client cannot forge.
fn forwarded_for(headers: &HeaderMap) -> Option<IpAddr> {
    let last = headers.get_all("x-forwarded-for").iter().next_back()?.to_str().ok()?;
    let entry = last.rsplit(',').next()?.trim();
    entry.parse::<IpAddr>().ok().or_else(|| entry.parse::<SocketAddr>().ok().map(|address| address.ip()))
}

pub fn header_text<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name)?.to_str().ok().map(str::trim).filter(|value| !value.is_empty())
}

#[cfg(test)]
mod tests {
    use http::Request;

    use super::*;

    fn parts(headers: &[(&str, &str)], connection: Option<ConnectionInfo>) -> Parts {
        let mut builder = Request::builder().uri("/");
        for (name, value) in headers {
            builder = builder.header(*name, *value);
        }
        let (mut parts, ()) = builder.body(()).unwrap().into_parts();
        if let Some(connection) = connection {
            parts.extensions.insert(connection);
        }
        parts
    }

    fn direct(tls: bool) -> Option<ConnectionInfo> {
        Some(ConnectionInfo { peer: "203.0.113.9:51000".parse().unwrap(), tls })
    }

    #[test]
    fn forwarded_headers_are_ignored_unless_trusted() {
        let parts = parts(&[("x-forwarded-for", "198.51.100.7"), ("x-forwarded-proto", "https")], direct(false));
        let client = Client::of(&parts, false);
        assert_eq!(client.ip, Some("203.0.113.9".parse().unwrap()));
        assert!(!client.secure);
    }

    #[test]
    fn the_last_forwarded_entry_wins_because_the_proxy_wrote_it() {
        let parts =
            parts(&[("x-forwarded-for", "10.0.0.1, 198.51.100.7"), ("x-forwarded-proto", "https")], direct(false));
        let client = Client::of(&parts, true);
        assert_eq!(client.ip, Some("198.51.100.7".parse().unwrap()));
        assert!(client.secure);
    }

    #[test]
    fn a_missing_or_unparseable_forwarded_header_falls_back_to_the_peer() {
        for headers in [&[][..], &[("x-forwarded-for", "unknown")][..]] {
            let client = Client::of(&parts(headers, direct(true)), true);
            assert_eq!(client.ip, Some("203.0.113.9".parse().unwrap()));
            assert!(client.secure, "TLS terminated here");
        }
    }

    #[test]
    fn forwarded_entries_may_carry_a_port() {
        let client = Client::of(&parts(&[("x-forwarded-for", "198.51.100.7:4711")], None), true);
        assert_eq!(client.ip, Some("198.51.100.7".parse().unwrap()));
    }
}
