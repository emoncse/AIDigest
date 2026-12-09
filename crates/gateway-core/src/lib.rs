//! Core of the AIDigest gateway.
//!
//! Everything in this crate is free of I/O: it turns bytes into decisions and
//! decisions into bytes, which is what makes the routing and translation logic
//! unit-testable without a network or a database.
//!
//! * [`model`] — the canonical (OpenAI-compatible) chat types and the domain
//!   records: providers, channels, audit log events.
//! * [`adapter`] — the [`adapter::ProviderAdapter`] trait and one
//!   implementation per vendor wire format.
//! * [`inject`] — channel system-prompt injection.
//! * [`routing`] — sequential / round-robin / weighted attempt planning and
//!   the per-route circuit breaker.
//! * [`cache`] — the atomically swapped configuration snapshot the request
//!   path reads from.
//! * [`crypto`] — AES-256-GCM sealing of provider keys and channel key
//!   generation / hashing.
//! * [`sse`] — an incremental Server-Sent-Events decoder.

pub mod adapter;
pub mod cache;
pub mod crypto;
pub mod inject;
pub mod model;
pub mod routing;
pub mod sse;

pub use adapter::{AdapterError, ProviderAdapter, ProviderTarget, StreamEvent, StreamTranslator};
pub use cache::{ChannelRuntime, ChannelSpec, InstallSummary, ProviderRuntime, ProviderSpec, RouteSpec, StateCache};
pub use crypto::{CryptoError, KeyHash, KeyVault, Secret};
pub use model::*;
pub use routing::{BreakerPolicy, BreakerState, HealthSnapshot, RouteHealth, RouteTarget, Router};
