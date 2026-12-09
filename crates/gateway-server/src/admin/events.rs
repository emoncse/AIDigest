//! The dashboard's live feed, as server-sent events.
//!
//! Two event types: `metrics`, a snapshot of the last minute pushed once a
//! second, and `request`, one per finished request. Both come from memory, so
//! the dashboard stays live even when PostgreSQL is slow.

use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::response::sse::{Event, KeepAlive, Sse};
use futures_util::{Stream, StreamExt, stream};
use tokio_stream::wrappers::BroadcastStream;

use crate::metrics::LiveEvent;
use crate::state::AppState;

pub async fn stream(State(state): State<AppState>) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    // Subscribe before taking the first snapshot, so nothing falls between.
    let live = BroadcastStream::new(state.events.subscribe());
    let first = LiveEvent::Metrics(Arc::new(state.metrics_snapshot()));

    let events = stream::once(async move { first })
        // A subscriber that falls behind skips events rather than stalling
        // the publisher; the next metrics snapshot brings it up to date.
        .chain(live.filter_map(|item| async move { item.ok() }))
        .filter_map(|event| async move {
            let data = event.to_json().ok()?;
            Some(Ok(Event::default().event(event.name()).data(data)))
        })
        // An event stream never ends on its own, which would hold a graceful
        // shutdown open until its deadline.
        .take_until(state.draining.clone().cancelled_owned());

    Sse::new(events).keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
}
