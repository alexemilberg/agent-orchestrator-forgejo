//! `GET /api/v1/events`: the change stream, as Server-Sent Events.
//!
//! Wire-compatible with the Go daemon (`backend/internal/httpd/events.go`):
//!
//! - `?after=<seq>` replays every change after `seq`, then streams live ones.
//!   `Last-Event-ID` (sent by a reconnecting EventSource) wins over the query.
//! - `?after=latest` starts at the head and first sends a `cursor` frame
//!   carrying its id, so an immediate reconnect replays the gap.
//! - A cursor ahead of the head (a replaced database) falls back to the head.
//! - Frames: `id: <seq>`, `event: <type>`, `data: <ChangeEvent JSON>`.
//! - `event: heartbeat` / `data: {}` every 10 seconds while idle.
//! - The response carries `X-Orc-Event-After: <starting cursor>`.
//! - A subscriber that falls more than `orc_store::LIVE_BUFFER` events behind
//!   is disconnected rather than silently skipped; it replays on reconnect.

use std::convert::Infallible;
use std::time::Duration;

use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use orc_store::{ChangeEvent, Store};
use serde::Deserialize;
use tokio::sync::{broadcast, mpsc};
use tokio_stream::wrappers::ReceiverStream;

use crate::envelope::ApiError;
use crate::router::Stopping;

const REPLAY_BATCH: usize = 512;
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(10);
pub const EVENT_AFTER_HEADER: &str = "x-orc-event-after";

#[derive(Debug, Default, Deserialize)]
pub struct EventsQuery {
    #[serde(default)]
    after: Option<String>,
}

/// The starting cursor and whether the client asked to start at the head.
fn parse_after(query: &EventsQuery, headers: &HeaderMap) -> Result<(i64, bool), ApiError> {
    let last_event_id = headers
        .get("last-event-id")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|v| !v.is_empty());
    let after = query.after.as_deref().unwrap_or("");
    let start_at_head = after == "latest" && last_event_id.is_none();
    let raw = if after.is_empty() || after == "latest" {
        last_event_id.unwrap_or("")
    } else {
        after
    };
    if raw.is_empty() {
        return Ok((0, start_at_head));
    }
    match raw.parse::<i64>() {
        Ok(seq) if seq >= 0 => Ok((seq, start_at_head)),
        _ => Err(ApiError::bad_request(
            "INVALID_AFTER",
            "after must be a non-negative integer or latest",
        )),
    }
}

pub async fn stream_handler(
    State(store): State<Store>,
    State(stopping): State<Stopping>,
    Query(query): Query<EventsQuery>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let (requested, start_at_head) = parse_after(&query, &headers)?;

    // Subscribe before reading the head, so a change committed during the
    // replay is either replayed or delivered live (then deduplicated by seq).
    let live = store.subscribe();
    let latest = store.latest_seq().await.map_err(|e| {
        ApiError::internal_cause(
            "EVENT_CURSOR_FAILED",
            "Could not inspect the event cursor",
            &e,
        )
    })?;
    let after = if start_at_head || requested > latest {
        latest
    } else {
        requested
    };

    let (tx, rx) = mpsc::channel::<Result<Event, Infallible>>(64);
    tokio::spawn(async move {
        // Shutdown ends the stream (the client reconnects to the next daemon);
        // otherwise it would hold the graceful shutdown open forever.
        tokio::select! {
            () = pump(store, live, after, start_at_head, tx) => {}
            () = stopping.wait() => {}
        }
    });

    let sse = Sse::new(ReceiverStream::new(rx)).keep_alive(
        KeepAlive::new()
            .interval(HEARTBEAT_INTERVAL)
            .event(Event::default().event("heartbeat").data("{}")),
    );
    Ok((
        [
            (EVENT_AFTER_HEADER, after.to_string()),
            ("x-accel-buffering", "no".to_string()),
        ],
        sse,
    )
        .into_response())
}

/// Feeds one client: optional cursor frame, replay, then live changes.
/// Ends when the client goes away, the store shuts down, or the client lags.
async fn pump(
    store: Store,
    mut live: broadcast::Receiver<ChangeEvent>,
    after: i64,
    start_at_head: bool,
    tx: mpsc::Sender<Result<Event, Infallible>>,
) {
    let mut sent = after;
    if start_at_head {
        let cursor = Event::default()
            .id(after.to_string())
            .event("cursor")
            .data("{}");
        if tx.send(Ok(cursor)).await.is_err() {
            return;
        }
    }

    loop {
        let batch = match store.events_after(sent, REPLAY_BATCH).await {
            Ok(batch) => batch,
            Err(err) => {
                tracing::warn!(error = %format!("{err:#}"), "event replay failed");
                return;
            }
        };
        let full = batch.len() == REPLAY_BATCH;
        for change in batch {
            if !send(&tx, &change, &mut sent).await {
                return;
            }
        }
        if !full {
            break;
        }
    }

    loop {
        tokio::select! {
            () = tx.closed() => return,
            received = live.recv() => match received {
                Ok(change) => {
                    if !send(&tx, &change, &mut sent).await {
                        return;
                    }
                }
                // Closing is safer than skipping: the client replays from its cursor.
                Err(broadcast::error::RecvError::Lagged(_)) => return,
                Err(broadcast::error::RecvError::Closed) => return,
            },
        }
    }
}

async fn send(
    tx: &mpsc::Sender<Result<Event, Infallible>>,
    change: &ChangeEvent,
    sent: &mut i64,
) -> bool {
    if change.seq <= *sent {
        return true;
    }
    let data = match serde_json::to_string(change) {
        Ok(data) => data,
        Err(_) => return true,
    };
    let frame = Event::default()
        .id(change.seq.to_string())
        .event(sse_event_name(&change.event_type))
        .data(data);
    if tx.send(Ok(frame)).await.is_err() {
        return false;
    }
    *sent = change.seq;
    true
}

fn sse_event_name(kind: &str) -> String {
    kind.replace(['\r', '\n'], "_")
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn q(after: Option<&str>) -> EventsQuery {
        EventsQuery {
            after: after.map(String::from),
        }
    }

    fn with_last_event_id(v: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert("last-event-id", HeaderValue::from_str(v).unwrap());
        h
    }

    #[test]
    fn after_parsing() {
        let none = HeaderMap::new();
        assert_eq!(parse_after(&q(None), &none).unwrap(), (0, false));
        assert_eq!(parse_after(&q(Some("7")), &none).unwrap(), (7, false));
        assert_eq!(parse_after(&q(Some("latest")), &none).unwrap(), (0, true));
        // A reconnect's Last-Event-ID wins over the initial head sentinel.
        assert_eq!(
            parse_after(&q(Some("latest")), &with_last_event_id("12")).unwrap(),
            (12, false)
        );
        assert_eq!(
            parse_after(&q(None), &with_last_event_id("5")).unwrap(),
            (5, false)
        );
        // An explicit number wins over the header.
        assert_eq!(
            parse_after(&q(Some("3")), &with_last_event_id("5")).unwrap(),
            (3, false)
        );
        for bad in ["-1", "abc", "1.5"] {
            assert_eq!(
                parse_after(&q(Some(bad)), &none).unwrap_err().code,
                "INVALID_AFTER",
                "{bad}"
            );
        }
    }

    #[test]
    fn event_names_cannot_inject_fields() {
        assert_eq!(sse_event_name("a\nb\rc"), "a_b_c");
    }
}
