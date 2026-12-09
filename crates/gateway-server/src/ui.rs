//! The admin dashboard, compiled into the binary.
//!
//! `web-admin/dist` is embedded at build time, so a deployment is one file.
//! Anything that is not an API route falls through to here: real files are
//! served with caching headers, and every other path gets `index.html` so the
//! single-page app can route it.

use std::borrow::Cow;

use axum::body::Body;
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use http::header::{CACHE_CONTROL, CONTENT_TYPE, ETAG, IF_NONE_MATCH};
use http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, Uri};
use rust_embed::{EmbeddedFile, RustEmbed};

use crate::error::ApiError;

#[derive(RustEmbed)]
#[folder = "../../web-admin/dist"]
// A backend-only build (no `pnpm build` yet) still compiles and serves the
// notice below instead of the dashboard.
#[allow_missing = true]
struct Assets;

const INDEX: &str = "index.html";

/// Vite fingerprints everything under `assets/`, so those never change.
const IMMUTABLE: HeaderValue = HeaderValue::from_static("public, max-age=31536000, immutable");
const REVALIDATE: HeaderValue = HeaderValue::from_static("no-cache");

/// The dashboard loads only its own scripts and talks only to its own origin.
/// Inline styles are allowed because the chart and editor libraries set them.
const CONTENT_SECURITY_POLICY: HeaderValue = HeaderValue::from_static(
    "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; \
     font-src 'self'; connect-src 'self'; object-src 'none'; base-uri 'self'; form-action 'self'; \
     frame-ancestors 'none'",
);

const NOT_BUILT: &str = "<!doctype html><meta charset=\"utf-8\"><title>AIDigest</title>\
<body style=\"font:16px system-ui;background:#0b0d12;color:#d7dbe3;padding:3rem;max-width:42rem\">\
<h1 style=\"font-size:1.25rem\">The dashboard is not in this build</h1>\
<p>The gateway and its API are running. To include the admin UI, build it and rebuild the binary:</p>\
<pre style=\"background:#151922;padding:1rem;border-radius:.5rem\">pnpm --dir web-admin install\n\
pnpm --dir web-admin build\ncargo build --release</pre>";

pub async fn serve(method: Method, uri: Uri, headers: HeaderMap) -> Response {
    let path = uri.path().trim_start_matches('/');

    // A mistyped API path should say so in the API's own format, not hand
    // back a web page.
    if ["api/", "v1/"].iter().any(|prefix| path.starts_with(prefix)) || matches!(path, "api" | "v1") {
        return ApiError::not_found("Endpoint").into_response();
    }
    if !matches!(method, Method::GET | Method::HEAD) {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }

    if let Some(file) = Assets::get(path).filter(|_| !path.is_empty()) {
        let cache = if path.starts_with("assets/") { IMMUTABLE } else { REVALIDATE };
        return respond(&headers, file, cache, path == INDEX);
    }
    // Something that looks like a file but is not one is a 404; everything
    // else is a client-side route.
    let last_segment = path.rsplit('/').next().unwrap_or_default();
    if last_segment.contains('.') {
        return StatusCode::NOT_FOUND.into_response();
    }
    match Assets::get(INDEX) {
        Some(index) => respond(&headers, index, REVALIDATE, true),
        None => document(Response::new(Body::from(NOT_BUILT))),
    }
}

fn respond(request: &HeaderMap, file: EmbeddedFile, cache: HeaderValue, is_document: bool) -> Response {
    let etag = format!("\"{}\"", hex::encode(&file.metadata.sha256_hash()[..16]));
    let unchanged = request.get(IF_NONE_MATCH).and_then(|value| value.to_str().ok()).is_some_and(|candidates| {
        candidates.split(',').any(|candidate| candidate.trim().trim_start_matches("W/") == etag)
    });

    let body = if unchanged {
        Body::empty()
    } else {
        Body::from(match file.data {
            Cow::Borrowed(bytes) => Bytes::from_static(bytes),
            Cow::Owned(bytes) => Bytes::from(bytes),
        })
    };
    let mut response = Response::new(body);
    if unchanged {
        *response.status_mut() = StatusCode::NOT_MODIFIED;
    }

    let headers = response.headers_mut();
    if let Ok(content_type) = HeaderValue::from_str(file.metadata.mimetype()) {
        headers.insert(CONTENT_TYPE, content_type);
    }
    if let Ok(etag) = HeaderValue::from_str(&etag) {
        headers.insert(ETAG, etag);
    }
    headers.insert(CACHE_CONTROL, cache);
    headers.insert(HeaderName::from_static("x-content-type-options"), HeaderValue::from_static("nosniff"));
    if is_document { document(response) } else { response }
}

/// Headers for the HTML document itself.
fn document(mut response: Response) -> Response {
    let headers = response.headers_mut();
    headers.entry(CONTENT_TYPE).or_insert(HeaderValue::from_static("text/html; charset=utf-8"));
    headers.entry(CACHE_CONTROL).or_insert(REVALIDATE);
    headers.insert(HeaderName::from_static("content-security-policy"), CONTENT_SECURITY_POLICY);
    headers.insert(HeaderName::from_static("x-frame-options"), HeaderValue::from_static("DENY"));
    headers.insert(HeaderName::from_static("referrer-policy"), HeaderValue::from_static("no-referrer"));
    headers.insert(HeaderName::from_static("x-content-type-options"), HeaderValue::from_static("nosniff"));
    response
}
