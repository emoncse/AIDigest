//! End-to-end tests: a real gateway on a real socket, a real PostgreSQL
//! database per test, and scripted HTTP servers standing in for the vendors.

// The workspace denies these so that no request path can panic. Here a panic
// is how a test fails, and clippy's `allow-*-in-tests` settings only reach
// `#[test]` functions, not the helpers they share.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod admin;
mod common;
mod lifecycle;
mod proxy;
mod routing;
mod streaming;
mod vendors;
